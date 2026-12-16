//! Stage runner for a movement transition: walks from interpreting a line through designing,
//! briefing, plate delivery, arrival, and resident persona creation.

use std::time::Instant;

use super::stage::{
    Briefed, arrive, brief_design, brief_text, design_text, painted_looks, plate_inputs,
    reading_text, resident_persona,
};
use super::{MoveError, MoveOptions};
use crate::dev_client::post_json;
use crate::dev_http::DevReply;
use crate::movement::brief::BriefCharacter;
use crate::movement::interpret::retry_after;
use crate::movement::routes::{
    BackRequest, DesignReply, DesignRequest, InterpretReply, InterpretRequest, path as move_path,
};
use crate::movement::transition::{Deadlines, Transition, format_trace};
use crate::movement::types::{
    Clarification, Declared, Interpreted, MoveIntent, MoveKind, PartyMember, TransitionStage,
    Unclear,
};
use crate::movement::walk::{Through, walk_through};
use crate::persona::request::PersonaSummary;
use crate::persona::{Painting, deliver_plate};
use crate::world::request::WorldReply;

/// A line a character said toward going somewhere (`move act`): who said it and the situation
/// they said it in. Jev reads such a line as declared a move.
pub(in crate::movement) struct Said<'a> {
    pub(in crate::movement) speaker: &'a str,
    pub(in crate::movement) situation: &'a str,
}

/// One transition being walked through its stages, with the text printed so far.
struct Walk {
    transition: Transition,
    clock: Instant,
    report: Vec<String>,
}

impl Walk {
    fn start(line: &str) -> Self {
        let clock = Instant::now();
        let transition = Transition::start(1, line, 0, Deadlines::default());
        Self {
            transition,
            clock,
            report: Vec::new(),
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Moves to the next stage with a record of `detail`.
    fn advance(&mut self, detail: &str) -> Result<(), MoveError> {
        let now = self.now_ms();
        self.transition
            .advance(now, detail)
            .map(|_| ())
            .map_err(|error| self.failed(error.key(), &error.to_string()))
    }

    /// Moves to the next stage with a record of `detail`, as of `at_ms` on the walk's clock (a
    /// stage that was passed while others were shown).
    fn advance_at(&mut self, at_ms: u64, detail: &str) -> Result<(), MoveError> {
        self.transition
            .advance(at_ms, detail)
            .map(|_| ())
            .map_err(|error| self.failed(error.key(), &error.to_string()))
    }

    /// Fails the transition and returns the report that ends in its failed record.
    fn failed(&mut self, key: &str, message: &str) -> MoveError {
        let now = self.now_ms();
        self.transition.fail(now, key, message);
        self.report.push(format_trace(self.transition.records()));
        MoveError::Failed {
            report: self.report.join("\n"),
            key: key.to_owned(),
            message: message.to_owned(),
        }
    }

    /// Asks Jev for one reading of the request; a refusal or a route that cannot be reached fails
    /// the transition.
    async fn read(
        &mut self,
        port: u16,
        request: &InterpretRequest,
    ) -> Result<Interpreted, MoveError> {
        match post_json::<_, InterpretReply>(port, move_path::MOVE_INTERPRET, request).await {
            Ok(DevReply::Done { value }) => Ok(value),
            Ok(DevReply::Rejected { error, message }) => Err(self.failed(error.key(), &message)),
            Err(error) => Err(self.failed("route_unreachable", &error.to_string())),
        }
    }

    /// Records that the line is read a second time, with the reason of the first reading: the
    /// record's time is the end of the first attempt.
    fn retry(&mut self, refused: &Clarification) {
        let now = self.now_ms();
        self.transition.note(
            now,
            &format!("retry reason={}", clarification_text(refused)),
        );
    }

    /// Ends a line that is not a movement: the transition fails with its key and the answer is
    /// printed, not refused.
    fn unmoved(mut self, key: &str, message: &str) -> String {
        let now = self.now_ms();
        self.transition.fail(now, key, message);
        self.report.push(format!("not moved: {message}"));
        self.finished()
    }

    /// Ends a walk that stopped on a stage: the trace of the records so far.
    fn finished(mut self) -> String {
        self.report.push(format_trace(self.transition.records()));
        self.report.join("\n")
    }
}

/// What a clarification leaves unclear, in a sentence, with the model's reason when it gave one.
fn clarification_text(clarification: &Clarification) -> String {
    let what = match clarification.unclear {
        Unclear::Destination => "the movement names no destination",
        Unclear::Other => "the line cannot be read as one movement",
    };
    match clarification.reason.as_deref() {
        Some(reason) => {
            let reason: Vec<&str> = reason.split_whitespace().collect();
            format!("{what}: {}", reason.join(" "))
        }
        None => what.to_owned(),
    }
}

/// The stages in order, stopping after `stop`; `None` runs the whole path (`move say`, `move act`).
/// `said` is the character who said `line` toward going somewhere in `move act`: the line is
/// printed first, and Jev is told who said it and that it was meant as a move. `options.plate`
/// makes the plate and puts it on the scene, after the sights on the way when the design has any.
pub(in crate::movement) async fn walk(
    port: u16,
    line: &str,
    stop: Option<TransitionStage>,
    present: &[PersonaSummary],
    said: Option<Said<'_>>,
    options: &MoveOptions,
) -> Result<String, MoveError> {
    let party: Vec<PartyMember> = present
        .iter()
        .map(|summary| PartyMember {
            id: summary.id.clone(),
            display_name: summary.display_name.clone(),
        })
        .collect();
    let mut walk = Walk::start(line);
    if let Some(said) = &said
        && options.to.is_none()
    {
        walk.report.push(format!("{} says: {line}", said.speaker));
    }
    let context = said.as_ref().map(|said| said.situation);
    let declared = if said.is_some() {
        Declared::Move
    } else {
        Declared::Unknown
    };

    let reading = match (&options.to, &said) {
        // The caller's reading of where the line goes stands: the speaker (or the party) walks
        // there, and the line is not read a second time.
        (Some(to), Some(said)) => Interpreted::Move {
            intent: MoveIntent {
                kind: MoveKind::Walk,
                who: if options.party.is_empty() {
                    vec![said.speaker.to_owned()]
                } else {
                    options.party.clone()
                },
                to: to.clone(),
                line: line.to_owned(),
            },
            back_to: None,
        },
        _ => {
            let mut request = InterpretRequest {
                line: line.to_owned(),
                speaker: said.as_ref().map(|said| said.speaker.to_owned()),
                context: context.map(str::to_owned),
                declared,
                refused_before: None,
                party: party.clone(),
                model: None,
            };
            let mut reading = walk.read(port, &request).await?;
            // One more reading, never a loop: Jev found no destination in a line said toward
            // going somewhere, so it is shown its own reason and asked again.
            if let Some(refused) = retry_after(&reading, declared).cloned() {
                walk.retry(&refused);
                request.refused_before = Some(refused);
                reading = walk.read(port, &request).await?;
            }
            reading
        }
    };
    let (intent, back_to) = match reading {
        Interpreted::Move { intent, back_to } => (intent, back_to),
        Interpreted::NotAMove => {
            return Ok(walk.unmoved("not_a_move", "the line is not a movement"));
        }
        Interpreted::NeedsClarification(clarification) => {
            return Ok(walk.unmoved("needs_clarification", &clarification_text(&clarification)));
        }
    };
    walk.report.push(reading_text(&intent));
    // A move back to a place the party has been to names it by id, for the runner to branch on.
    if let Some(place) = &back_to {
        walk.report.push(format!("back_to={place}"));
    }
    walk.advance(&format!(
        "kind={} who={} to={} back_to={}",
        intent.kind.key(),
        intent.who.join(","),
        intent.to,
        back_to.as_deref().unwrap_or("-")
    ))?;
    if stop == Some(TransitionStage::Interpreting) {
        return Ok(walk.finished());
    }
    // A move back to a place the party has been to goes back to it as it was left: no design and
    // no plate are spent on it.
    if let Some(place) = back_to {
        let request = BackRequest { place };
        let kept: crate::world::KeptPlace =
            match post_json::<_, WorldReply<crate::world::KeptPlace>>(
                port,
                move_path::MOVE_BACK,
                &request,
            )
            .await
            {
                Ok(DevReply::Done { value }) => value,
                Ok(DevReply::Rejected { error, message }) => {
                    return Err(walk.failed(error.key(), &message));
                }
                Err(error) => return Err(walk.failed("route_unreachable", &error.to_string())),
            };
        walk.report
            .push(format!("back at place={} ({})", kept.id, kept.name));
        return Ok(walk.finished());
    }

    let design_request = DesignRequest {
        intent: intent.clone(),
        party: party.clone(),
        context: context.map(str::to_owned),
        model: None,
        walk: options.walk.ask(options.plate.as_deref()),
        residents: options.residents.clone(),
        approach: None,
    };
    let design =
        match post_json::<_, DesignReply>(port, move_path::MOVE_DESIGN, &design_request).await {
            Ok(DevReply::Done { value }) => value,
            Ok(DevReply::Rejected { error, message }) => {
                return Err(walk.failed(error.key(), &message));
            }
            Err(error) => return Err(walk.failed("route_unreachable", &error.to_string())),
        };
    walk.report.push(design_text(&design));
    walk.advance(&format!(
        "place={} things={} placements={} residents={} left_behind={} stages={}",
        design.place,
        design.things.len(),
        design.placements.len(),
        design.residents.len(),
        design.left_behind.len(),
        design.stages.len()
    ))?;
    if stop == Some(TransitionStage::Designing) {
        return Ok(walk.finished());
    }

    let Briefed {
        characters,
        shown,
        brief,
        picture,
    } = match brief_design(port, &design, present).await {
        Ok(briefed) => briefed,
        Err((key, message)) => return Err(walk.failed(&key, &message)),
    };
    walk.report.push(brief_text(&brief));
    if let Some(words) = picture {
        walk.report.push(format!("picture: {words}"));
    }
    walk.advance(&format!(
        "prompt_chars={} references={}",
        brief.prompt.chars().count(),
        brief.references.len()
    ))?;
    if stop == Some(TransitionStage::Briefing) {
        return Ok(walk.finished());
    }
    let Some(name) = options.plate.as_deref() else {
        walk.report
            .push("Generating, locating and placing were not run: give plate=NAME.".to_owned());
        return Ok(walk.finished());
    };
    let (placed, sheets) = match plate_inputs(port, &design, &characters, shown).await {
        Ok((placed, sheets, lines)) => {
            walk.report.extend(lines);
            (placed, sheets)
        }
        Err((key, message)) => return Err(walk.failed(&key, &message)),
    };
    let painting = Painting {
        prompt: &brief.prompt,
        avoid: &brief.avoid,
        sheets: &sheets,
    };
    if design.stages.is_empty() {
        match deliver_plate(port, name, &painting, placed, None).await {
            Ok(summary) => walk.report.push(summary),
            Err((step, error)) => return Err(walk.failed(step.key(), &error.to_string())),
        }
        // deliver_plate runs the three stages in one call, so their records are written after it.
        walk.advance(&format!("plate={name} generated and stored"))?;
        walk.advance("characters located and named in the picture")?;
        walk.advance("backdrop swapped behind the scene")?;
    } else {
        let movers: Vec<BriefCharacter> = characters
            .iter()
            .filter(|character| {
                design
                    .placements
                    .iter()
                    .any(|placement| placement.character == character.id)
                    && !design
                        .residents
                        .iter()
                        .any(|resident| resident.id == character.id)
            })
            .cloned()
            .collect();
        let began_ms = walk.now_ms();
        let through = Through {
            port,
            plate: name,
            design: &design,
            movers: &movers,
            placed: &placed,
            arrival: painting,
            owner: said.as_ref().map(|said| said.speaker),
            options: &options.walk,
        };
        let walked = match walk_through(through).await {
            Ok(walked) => walked,
            Err(failure) => return Err(walk.failed(&failure.key, &failure.message)),
        };
        walk.report.extend(walked.lines);
        // The place was made, scanned and named while the sights were shown; it went up after the
        // last of them.
        let made_ms = began_ms + walked.made_ms.unwrap_or_default();
        let arrived_ms = began_ms + walked.arrived_ms.unwrap_or_default();
        walk.advance_at(made_ms, &format!("plate={name} generated and stored"))?;
        walk.advance_at(made_ms, "characters located and named in the picture")?;
        walk.advance_at(arrived_ms, "backdrop swapped behind the scene")?;
    }
    walk.report.push(arrive(port, name, &design).await);
    // A resident has a persona only once the plate has named them in the scene, made to fit the
    // person as painted.
    let painted = match &said {
        Some(said) if !design.residents.is_empty() => {
            painted_looks(port, said.speaker, name, &mut walk.report).await
        }
        _ => Vec::new(),
    };
    for resident in &design.residents {
        let line = resident_persona(port, resident, &design.place, &painted).await;
        walk.report.push(line);
    }
    Ok(walk.finished())
}
