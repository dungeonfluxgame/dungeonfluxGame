# Pre-combat play: the owner's decisions and principles

Owner, 2026-11-29: "I want to make sure every feature works until we get to combat as this requires
more research" and "lets plan deeper every thing before combat". This records every decision made
for the two launch milestones on GitHub, **Website to first scene** (tracking #1864) and **First
scene to combat** (tracking #1918), and the principles used to settle the questions the owner did
not answer one by one. It governs those issues. Where it disagrees with an older plan, this wins
and the older plan is updated under #1917.

The game is df-table-host + df-playground, hosted in the browser. Combat is the next milestone; until
then a fight stops at the combat stub (#1890).

## The five principles

The owner answered five overarching questions so that the rest could be decided in their style.

1. **Rules, with DM rulings.** The 2024 SRD is enforced in code. Where it is silent or awkward, the
   narrator makes a quick, consistent ruling, recorded so it is applied the same way next time.
2. **The game decides.** A call that is not about one player's own hero is made by the game (Jev,
   closed schema, validated in code) and play keeps moving. The host can override it.
3. **Anything goes, real consequences.** Players can try anything. The world reacts honestly and
   remembers, even when that is harsh.
4. **Rich and cinematic.** Full pictures, voices and narration, even if a turn takes a little longer.
5. **Core now, polish later.** Every chosen feature ships its core at launch and deepens later.

Standing rules still apply: no string or keyword matching for gameplay decisions; only spoken words
are voiced; play is driven entirely from the phones and a timeout default is a defect; it is an
adult game with no filter on what players type.

## Decisions the owner made directly (2026-11-29)

| Area | Decision |
| --- | --- |
| Launch path | Players launch from the website and play hosted in the browser (#1823) |
| AI costs | Paid from our metered credit (#1829, #1839) |
| Payment processors | Launch with both Stripe and PayPal; the customer chooses one at checkout (#1829) |
| Refunds larger than unused credit | Keep the table funded: take only unused credit, the company absorbs the rest; credit the table later frees is kept back and the account is flagged for review (#1974) |
| Hostile acts | Hand off to a combat stub: rolls and damage stay, people have hit points, a fight stops at "a fight breaks out"; town consequences are in (#1889-#1892) |
| Party moves | The party can split up; groups take turns (#1868) |
| Adventures | Free-roam explore, story quests, the town-to-tomb journey and the painter's day must all work (#1894, #1897-#1899) |
| Safety | Full set: lines and veils at Play now, an X-card on every phone, a host pause (#1907, #1908) |
| Rests and XP | Rests now (#1903); XP and level-up with combat |
| Picture wait | A new picture within 60 s of the action, narration covering the wait (#1866) |
| No images | Play continues on text with the last picture up and a small notice (#1867) |
| World clock | A day clock, light and darkness, and SRD conditions outside combat (#1902, #1904, #1905) |
| Jump in | The host approves a newcomer, who then joins any time with a narrated entrance (#1921) |
| Jump out | A leaving player's hero is written out of the scene and returns the same way (#1922) |
| Pause | Freeze everything behind a pause screen; phones browse but cannot act (#1919) |
| Who pauses | Host and co-hosts (acting host) only; players use the X-card to skip a moment (#1919) |
| Auto-pause | When the TV closes, every phone is away, or credit is nearly spent; not when only the host is away (#1920) |
| Turns | Round-robin queue by seat, queue position on each phone (#1925) |
| Session end | The host ends it any time; the narrator wraps up the moment (#1926) |
| Backstory | Generated from the hero; the player rerolls or edits it (#1929) |
| Backstory use | Flavour only: people react to it; it never drives quests or reveals secrets (#1930) |
| Session zero | Tone and style, and novice help per player (#1933, #1934); content rating stays mature |
| Onboarding | Learn in play: guided first turns, "What can I do?", hold-to-explain; no tutorial (#1934) |
| Private play | Whisper to the DM, whisper to a character, secret rolls, party chat (#1939-#1942) |
| Whisper cue | No cue on the TV at all (#1939) |
| World scope | Overland travel, traps and hazards, companions and mounts, party stash and loot (#1943-#1948) |
| Memory | People, factions and town reputation, all scoped to the campaign (#1936-#1938) |
| Spectators | Not at launch |
| Credit in play | Host-only meter, a warning at about 20% left, then auto-pause and top-up (#1927) |
| Languages | Any language the table picks for narration and voices; main languages for UI text (#1950) |
| Input filter | None: "its an adult game, no filters" |
| Host leaves | The longest-seated player is auto-promoted to acting host (#1924) |
| Downtime | Simple downtime between sessions, one activity per hero (#1949) |

## Decisions derived from the principles

These were open in the plans and were settled by the five principles. The owner can override any of
them; each names the principle it follows.

**Session lifecycle**
- A newcomer's hero is built at the party's level (1: rules).
- A hero at 0 hit points outside combat makes death saving throws from the phone; if the hero dies,
  the player can make a new hero who joins through the newcomer flow (1, 3).
- Timings, all settings with these defaults (2): the TV counts as closed after 30 s without its
  link; every phone is away after 5 minutes; the host is replaced by the acting host after 3 minutes
  away; a player counts as leaving after an explicit Leave tap or 10 minutes away.
- A seat that holds the queue for 30 s is passed over: the turn moves to the next seat. The game never
  acts or answers for the player (2, standing rule).
- On pause, music fades to a quiet ambient bed under the pause screen and stops after 10 minutes
  (4).
- A rest is proposed by one player and offered to the others in the group; each hero joins or stays
  out, since a rest is about that player's own hero (2).
- The first scene is prepared during session zero, so the opening plate is ready when Start is pressed
  (4).
- Narration voice and music are on by default in hosted sessions and charged to credit; the host can
  turn them off (4). The owner's rule that spending needs the toolbar switch stays for the dev host.

**Story and people**
- A backstory never gives a mechanical bonus, and claims in it never become world facts (1, owner's
  flavour-only decision).
- Evil alignments are allowed (3, adult game).
- At most one callback to earlier events per scene, chosen by the narrator (2, 4).
- The recap at Continue and at session end is narrated (voiced) with stills; video recaps come later
  (4, 5).
- The adventure's premise is shown before heroes are made, so players build heroes for it (4).
- No difficulty slider: DCs come from the rules' ladder, with the narrator's rulings (1).
- Rolls show on the TV for everyone, except secret checks, which stay on the player's phone (1, owner's
  secret-rolls decision).

**World and items**
- Actions outside combat declare their time cost, and the day clock advances by it (1).
- A theft victim keeps seeing their old purse until they notice the theft (3).
- When two players claim the same loot, the game decides by who found it and who can use it; the host
  can override (2).
- A companion follows its owner's directions and otherwise acts on its own personality (2, 3).
- Places only heard of go on the map as unvisited places that can be tapped (2, 4).
- The painter's gallery shows only paintings the hero still owns, and paintings can be sold (3).

**Table**
- The table language defaults to the host's browser language and is set in session zero (2).
- Plan-only notes stay on the phones, with a tap to show them on the table (secrecy).
- Players confirm they are adults at sign-up. Using the microphone asks for consent once (adult game).
- No reduced-motion mode: the page never honours prefers-reduced-motion (owner decision, earlier).

**The in-host runner** (planning/in-host-runner.md)
- Each hero's persona and reference sheet are prepared during session zero, with the opening scene,
  so Start is fast (4).
- Only the four chosen adventures (explore, story quests, town-to-tomb, the painter's day) move to the
  in-host runner. Story quests are the `@flow` storyteller quests the owner chose ("Lantern Bait"
  style, with a quest board, clues and hints), so `@flow` moves with them. The beats-thread and
  dice-gauntlet scenarios stay on the bash runner for development and are retired with it at cutover
  unless a later issue asks for them (5).
- Until the combat stub (#1890) lands, a hostile line plays as it does today (an act, a check and a
  damage roll); the slice that delivers #1889 and #1890 replaces it (5).
- A judge that cannot be reached is never treated as an answer: the line is offered back ("Send it
  again"). Only a line the judge did read, where no reading stands, is played as an act (1, 2).
- The 100-action list from November was not kept in the repository; #1899 makes a new list and
  tracker under `development/`.
- The 30 s pass-over only moves the queue to the next seat; the ask stays open and nothing is answered
  for the player (2, standing rule).
- A picture that lands during a pause is held and shown at resume; nothing on the TV changes while
  paused (4).
- While one group has the TV, other groups' background work (designs, pictures) keeps running and
  their phones can queue lines; their turns play when their group has the TV, and nothing of theirs is
  shown or voiced meanwhile (2, 4).
- Beats files stay the authoring format for now, read by a typed parser that refuses unknown
  directives; moving to the campaign package format is later work (5).
- A file store behind the same interface is acceptable until PostgreSQL storage (#1841) lands, as long
  as it is scoped to the campaign (#1938) (5).
- Parity between the bash runner and the in-host runner is judged on structure (intent, handler, place,
  inventory, thing states, rolls, speech, who saw what); wording and pictures are judged on live
  evidence by the adversarial judge (1, 4).
- The painter's day's declared actions are not voiced; only spoken words in a declare line are said
  (standing rule).
- A safety check that cannot be reached fails closed: the line or picture is held, the check is
  retried, and if it still fails the narrator moves on without the held content (safety first).
- On resume, a line that was cut off by the pause is replayed from its start; resuming mid-word is
  later polish (4, 5).
- When the acting group has nothing queued and another group submits a line, the TV hands to that group
  as soon as the acting group's current step finishes; the acting group's open ask stays open (2).
- An unreached safety check is retried once; if it still cannot be reached, the held content is dropped
  and the narrator moves on (safety first, 5).
- When "a fight breaks out" (#1890), play stops for the heroes in that fight until the host ends the
  stub; other groups keep playing (2, 3).
- Automatic pauses: the TV coming back resumes play by itself; a phone coming back after every phone
  was away waits for the host's Resume; a credit pause waits for the host's top-up or continue-on-text
  choice (#1920) (2).
- An answer that arrives for an ask that has already closed is not silently dropped: the phone is told
  the moment passed and its line is offered back (4).
- The coordinator owns the shared runner contracts (the per-group queue types, the step commit and
  effects, the runner and playout event names, the audience type) and freezes them in the first slice
  that uses them.
- Timed displays such as the quest board's 40 s are display holds only; nothing waiting on a player
  ever ends by a timer (standing rule).

**Hosted placement** (planning/hosted-placement.md)
- At launch a placed game holds its session's provider keys in memory only, received at start and
  never written to disk or logs; an egress-only key holder is later hardening (5).
- At launch each session runs as a native child process in its own systemd slice; one container per
  session is later hardening (5).
- How many live tables and on what machine is the owner's call (#1825, spending); until then the
  design uses 4 hosts on one machine and one placed session per account as placeholders.
- A table with every phone away is released after 15 minutes and abandoned after 12 hours, as the
  hosted research proposes; a released table's saved state is kept for the campaign's life so
  Continue works (2).
- Real-phone microphone tests use the staging domain over HTTPS; a development tunnel is also allowed
  for the coordinator's tests (2).
- A campaign never has two live tables at once (5).
- Phones join with the signed join link and their seat key; only the host needs an account, and
  players may sign in to keep their heroes (#1848) (2).
- The placement owner holds the host-side fence through a dedicated database role (`df_table_placer`)
  in the portal process; a separate placement daemon is later hardening (5).
- If the portal is silent for more than 120 seconds, signed-in seats pause (fail closed) until it is
  back; guests keep their seats (safety first).
- The launch edge is nginx on the hosted machine; another edge can be swapped in later behind the same
  route file (5, swappable boundaries).
- The hosted image provider is fal at launch, chosen by config and swappable (5, swappable
  boundaries).
- Start may go ahead when a signed-in campaign member never joins the table; the seats at the table
  are the party (2).
- **Transport at launch (flagged for the owner).** AGENTS.md calls for generated RPC contracts over the
  planned gRPC-over-WebSocket bridge. The game the owner chose (df-table-host + df-playground) talks
  over HTTP long polls with JSON. At launch it keeps the long poll, behind an edge that is
  transport-neutral; moving the game to the RPC bridge is later work with its own issue. This follows
  "core now, polish later" (5); the owner can override it.
- Start is a host (or acting host) control: only the host or a controller the host delegated starts the
  game, as #1849 already states; other seats see who can start (2).
- Host controls (2026-12-06): on a local table the host is the seat whose phone came in with the host
  link (the room link plus a host key); the link is shown only on the loopback host page and in the
  `players` report, never on the TV. Start, room privacy and every host choice from another seat are
  refused `not_host`. A host claim opens nothing: the TV stays on the home screen until the host chooses.
  The host menu (Continue, New adventure, Join session, Characters, Settings) moves the TV focus, and
  the lobby opens when the host picks New adventure or Join session; the lobby has a Back to home
  screen button until the game starts. New adventure is Free roam or Story. Story is the predefined
  "The Bell Before Dusk", one of two rolled plots (a setting, a tone and a trouble drawn from content
  lists) or a custom plot the host writes; the lobby shows the story's title and hook, and Start waits
  until the story is written (`opening_not_ready`). Start no longer plots a story.
- A story picked in the lobby is what Start plays (2026-12-06, owner: "Yes, wire it"). Free roam
  starts the table's scenario as before. For a story the host seats the party's heroes as the stored
  story's players (`persona::story::seat_heroes`), writes the story's beats under
  `artifacts/tmp/scenario/` (`seat::story_scenario`: `@flow`, each place's plate name, words and
  situation, and one `@story_cast` line for every character that is no player; built from the stored
  story alone, so the sampler, a rolled plot and a custom plot go the same way) and starts the dev
  runner on them. A story that was not written, cannot be read or has no place refuses Start
  (`not_ready`, `SEAT start refused reason=no_story`; a story lost between the check and the launch is
  `SCENARIO start_failed cause=no_story`): Start never falls back to free roam, and the phone offers
  no Start while a picked story does not stand.
  - The loop is the storyteller's (`persona story next`, `clues`, `narrate`, `phase`). The dungeon
    master's opening is the kickoff's hook, said once. A move whose speaker is a seat's hero is that
    player's: the seat's phone is asked what the hero does, with a talk card for each person in the
    picture and a look card for each thing in sight, and the run waits with no deadline. The intent
    judge reads the line: words spoken are said by the hero as written and voiced, and whom they were
    put to answers; a deed is never voiced or put in a bubble, the clue judge reads it as a look, and
    the dungeon master tells what came of it. Nobody speaks, chooses or answers for a seat's hero: a
    line put to one waits for that player's own move, a line the judge could not be reached for is
    sent again by the player, a seat that left is passed over for the party, and a move that does
    not stand is asked of the storyteller again and then of the party. A timeout default is a defect.
  - Every character of the story that is no player has a persona before the first move (kept, or
    written from who the story says they are). Who is at each place is the presence judge's reading
    of the plot (`persona story present`: a model call against the story's own ids, checked in code),
    never a word list. A place's plate is found by its name in the media library (the name carries
    the plot and the party's locked looks) and made when there is none: from the place's words, what
    is in sight there, who is there and the heroes' reference sheets, then scanned and everyone named
    in it. The first place's plate is made before the first move, each next place's while the place
    before is played. A served place leads onto the way and its stages, then the next place with its
    plate and music; the story's end ends the day and every seat is told.
  - Pace and who finds what (second round, 2026-12-06, after the first live day). The place's frame
    watch paints one scheduled plate at a time, a slot (60 s) apart at the least, and none cued by a
    line (`@frames parallel=1`, `gate=100`): the first live day kept four to six plates in the making
    at once, since the watch starts frames ahead of their slots to cover their making time, and
    every model call slowed. A close-up of a found clue still paints beside it. Looking at the
    evidence is the players': the storyteller is told the players are at the table
    (`players_at_table`), and the clue route judges only a player's line or deed, so nobody of the
    story finds a piece for them. Every seat's hero knows the story's people by name from the
    start, so the phone's cards, Talk list and Story log name them as the TV does. Someone of the
    story whose reference sheet the library holds (`ref-<id>.png`) is painted and named after it; a
    stored persona holds no look in words, so without a sheet a person is still drawn from who the
    story says they are.
  - Pace and who looks, enforced (third round, 2026-12-06, after the second live day). The host's
    Codex text runs pass one gate, one at a time unless `DF_TEXT_CODEX_PARALLEL` says more (`TEXT
    gated .. waited_ms= limit= outcome=`): on the second day a call that ran beside no other text
    call took 8 s on average and one that overlapped another 26 s. A said line asks the frame judge
    no model when its judgement could start no frame (a gate of 100 and nothing offered to look
    at: `PERSONA frame_not_judged`); the second day spent 170 s of model time on six such calls.
    The storyteller's move says its kind (`talk`, `act`, `look`, `work_out`, `set_off`), and a
    `look` or `work_out` move by anyone who is no player is refused in code and asked again with
    why (`PERSONA story_next_retried .. why="a look or work_out move by someone who is no player,
    .."`): told so in words only, the storyteller still sent townsfolk to read the evidence aloud.
  - A player's move is the player's own (fourth round, 2026-12-07, after the third live day, where
    that refusal looped 26 times at an opening and no player was ever asked). At a seated table
    the storyteller is asked for no goal for a seat's hero: when the move is a player's, the host
    returns it at once (to the room, no kind, a fixed goal the runner never plays; only the pace
    judge is asked), which the runner turns into an ask on the phone. An ask whose mover must be
    someone who is no player offers no look: its facts leave out what is unseen, seen and worked
    out, its instruction speaks of talk and act only, and its answer schema allows `talk | act`
    (they never lead the party off either). The refusal in code stays as the backstop, bounded
    (sixth round: after three refused answers in a row, for whatever reason, the move is handed
    to a seated player present; `PERSONA story_next_handed place= to= after_refusals=
    why=players_turn|chosen|refused_moves`). Nobody
    of the story answers the move that opens a place: one scene-setting move, then the players.
  - No judge is asked one question without end (fifth round, 2026-12-07, after the fourth live
    day, where the knowledge judge flagged one goal with no detail, was read as giving no
    answer, and was asked the same question a hundred times, 351 s of one townsperson's move).
    A knowledge flag with no detail is the judge's refusal in the engine's own words: the move
    is asked again. A story judge whose answer does not read is asked three times in all, each
    time told why, and then gives no reading (`PERSONA judge_gave_up operation= after=3`), with
    a fixed outcome that never stops play and never lets through what was not judged: pace and
    stage not served, a goal refused and the move asked again, a line that finds no clue, a
    looked-at thing taken as no known one, a narrator's line not said, nothing more revealable;
    only the names judge lets its texts stand, having no name to refuse them with. An arrival
    sets the scene of its place only: the hook is told once (read aloud at Start for a story
    played from the seats, else at the first place), and every arrival after that is told so
    (`known.hook_told`) and does not say it again.
  - Leaving, the way, dice and looks (sixth round, 2026-12-07, after the fourth live day played
    through scene 1, the way and into scene 2; one townsperson's move there took 1,160 s over
    about 95 refused answers).
    - The storyteller's asking has a bound at a seated table: after three refused answers in a
      row, for whatever reason, the move is the seated player's (`why=refused_moves`); with no
      seated player present it is asked until a move stands, as before. A townsperson's move is
      asked for without the story's hidden side (no truth, culprit, motive, secrets, evidence,
      what a beat turns on, or what play has found), and its instruction builds the goal only
      on what was said, what is in sight and the speaker's guidance: the goals planned around a
      secret or a clue nobody had raised were what the knowledge judge kept refusing. The
      strike and what follows it keep the whole story.
    - Leaving a place is the player's move. A place judged served stays served (`Story::served`,
      `PERSONA story_served place= way_on=open`); the storyteller's ask there is made as at a
      place not left, so no townsperson leads the party off. The seat's ask carries the way on
      as its first card, the dungeon master says once that the way on is open, and the party
      leaves when a player's line is read as a move by the intent judge: the runner tells the
      host (`persona story phase set_off=true`, `PERSONA story_set_off place= to= left=`), which
      leaves only a place it holds served.
    - A way is one picture and one ask. The stored story says nothing of who travels with the
      party and a stage holds only its sight and one thing worth a look (no danger, nothing
      that needs a player), so the party travels alone: only seated players move on a way, the
      first stage asks (cards: the way on, a look at the thing worth one), and each later
      stage passes without a move (`PERSONA story_stage_passed stage= number= moves= set_off=
      passed=`) while the dungeon master tells it (how the first stage is passed: seventh
      round, below). The way's plate (`<place plate>-way.png`) is made with
      the next place's while the place is played and stays up for the whole way; without it
      the plate of the place left goes back up, never a close-up of it.
    - A line with a deed and spoken words plays both, the deed and then the words said to the
      person. A trade read with someone who sells nothing is the deed done to them (it was
      refused as `not_a_seller` three times and the line fell back to a bare act).
    - A line worded again after the reveal judge refused it is read again for the secrets it
      was told to keep back (`PERSONA reveal_told id= secrets= told=`); a deed in the talk (a
      line between asterisks) counts for a reveal condition as a thing shown. A move whose
      speaker has no line is no move: the storyteller is asked for another, told the goal that
      could not be played (`persona story next unplayed=`), three moves at most, then the
      party is asked.
    - A hero's act in a story goes to the check judge, on the free roam's own path
      (`persona check run` with the hero's rules sheet): when the rules call for a roll the
      player makes it on their phone, the host waits with no deadline and rolls for nobody,
      and the dungeon master tells the deed by how it came out; a failed or forbidden deed
      finds no clue.
    - People look the same in every picture: a story character may carry a `look` (one authored
      sentence), which the place plates, the frame watch's close-ups and the prompts that find
      people in a picture use ahead of the persona's job (`@story_cast .. | <look>`, `POST
      /dev/persona/looks`, `PERSONA story_look id= chars=`). The plot writer gives every
      character one; the plates' key follows it.
    - With ten or more people the storyteller's handles are written to one width (`person-01`
      .. `person-11`), so none is the start of another.
    - A card is played by what it is, never read by the intent judge (that is for typed lines).
      Every card of a story ask carries its thing: the way on (`way-on`), a look (`look-<n>`,
      the n-th thing in sight offered) and a talk (the person's id). The phone sends it back
      with the line; a look card is a close look at exactly its thing, which the clue judge is
      told (`persona story clues thing=`, `CluesRequest::thing`); a talk card's line is said to
      its person.
    - The intent reader no longer drops a plain line: a move toward something out of sight
      with no distance given is taken at the horizon (`from=assumed`), and `continue` on a
      line that names where it goes, with no approach under way, is left out
      (`unused_field=continue`).
    - The ending. The strike is asked for with what was said and done at the place, and when
      the party has already answered the danger the storyteller plays that outcome; the
      knowledge judge is told the danger strikes with the move (`striking_now`). At the last
      place there is no way on, and once the danger has struck the seat's ask is what the
      player does about it. An act there is a stand: checked as any act, then told by the
      storyteller from the deed, the roll and what the party holds and has done (`persona
      story narrate <place> stand`). The story closes with the dungeon master's epilogue
      (`... epilogue`): what became of what the story was about, only from what happened in
      play and what was found, what the party did not settle left open; one narrator ask (four
      attempts at most), read by the hidden judge as every line is. With it the host takes the
      story's mark, the clue board and the turn cue off the TV (`PERSONA story_closed`); then
      the seats are told.
    - At a table with seats the players are the seated heroes: the plot writer is told so and
      writes no player, and a plotted player that is no seated hero leaves the story at Start
      with whatever names it (`SCENARIO story_players_removed count= ids=`).
    - A persona written for a story's own new character belongs to that story. When a story is
      kept its new characters are recorded beside it (`persona/story_made.json`, id and title);
      the plot writer of another story is offered only stored personas outside that record, at
      most six, to cast only where they fit the premise (`PERSONA story_offered others=
      story_made=`), and is told the ids in use that no new character may take.
    - A Start is a new adventure: the lines the table heard and the party's notices are
      forgotten before the opening is heard (`SEAT story_log_cleared seats= lines=`).
  - A party of one, and who waits at the gate (seventh round, 2026-12-07, after the fifth live
    day, where one seat never got off the first stage of the way).
    - On the way a party of one is one person, and that is a scene: `persona story next` gives
      the seated player's own move there with nobody asked (it refused "fewer than two people"
      three times at every move, and the stage's move count never rose). The first stage is
      passed when a player goes on, by the way-on card or a line read as a move (`persona
      story phase set_off=true`; `set_off=true passed=true` on the stage's line); a look there
      is played and the seat is asked again. The going itself gets no word of the dungeon
      master's: the next stage or the place the party comes to is what is told.
    - An answer to a seat's line that the host refused (`answer_refused`: it named an id its
      speaker does not hold, or the like) is asked for again, three asks in all (`[answer NN]
      <who>: <answer refused, asked again (n of 3): ..>`); when no answer came the seat is told
      so. An id that is not one of the speaker's is still refused, never mended: ids are read
      exactly everywhere.
    - The text gate has two classes (`TEXT gated .. class=player|background ..`). A call the
      player waits on passes before every waiting background call, first come first served
      within a class, still one at a time; a run under way is never interrupted. Background:
      a persona's backfill and its privacy judge, a looked-at thing's sheet and which known
      thing it is, the frame watch's judge, and finding who is where in a picture
      (`backfill`, `privacy`, `story_item`, `story_item_which`, `frame`, `identify`). Every
      other operation is the player's. The fifth day's first ask came 409 s after the first
      place: backfills took 295 s of it and item sheets 64 s, ahead of the story's own calls.
  - The sampler played to its ending; what that day showed (eighth round, 2026-12-07, after
    the sixth live day).
    - A roll nobody taps is given up on the host too (`persona check abandon <hero>`, `CHECK
      cleared .. reason=abandoned`): its card leaves the phone and the TV, and nobody rolls for
      the player.
    - A question is owed only until its addressee answers it, and nothing owed carries over a
      change of place: the storyteller is told what was said elsewhere as `earlier` and what was
      said here as `recent`, and a goal that has its speaker say again what they already said
      here is refused as a repeat.
    - The dungeon master's word after a find tells the piece(s) that move found (`persona story
      narrate clue=<id>`, `known.just_now`), nothing found earlier and nothing still to work out.
    - A line refused for letting a secret out early is asked again told which secret to keep
      back (`keep_back=<id>`, `PERSONA reveal_kept_back`); the notice is for three failed asks.
    - The plot writer is asked three times in all, each ask told every refusal so far (`PERSONA
      story_plot_retried attempt= why=`), and its instruction says ids never name a hidden part.
    - A place whose plate cannot be made still plays, on the host's opening hall
      (`narrative::OPENING_BACKDROP`, `persona story stand-in`, `PERSONA story_plate_missing
      place= cause= stand_in=`), with who is there kept by the host; the plate is tried again on
      the frame schedule and goes up when it comes. A story that cannot be made ready tells the
      host seat so (`SCENARIO start_failed cause=story_not_ready`).
    - At the close the turn chip and the party's cards come down with the story's mark
      (`PERSONA story_closed .. turn_cue_cleared= party_cleared=`).
    - The intent judge is told what each person there is and how they look, so a line that
      addresses someone by what they are finds them.
    - At a seated table a said line sees nothing: a piece is seen by a look or a deed, and a
      said line only works out pieces already seen (held in code, whatever the judge answers).
    - The epilogue answers the hook's question part by part (who did it, the accused, the one
      behind it, the thing at stake), from the plot's truth and what was found; a part play did
      not establish is told as unproven, and someone there whose office is to judge rules.
    - The ending goes up on the TV after the epilogue (`persona story ending`: the chapter
      title card with "The End", the story's title and what the party found, the epilogue in
      the dungeon master's box), is held for its reading time (`PERSONA story_ending
      shown_ms=`) and comes down before the lobby. The phones get the same closing on Story.
    - Someone of the story who agrees to come along is with the party at the next place (the
      company judge at each set-off, `PERSONA story_companion id= from= to= joined=|left=`):
      counted present, listed to talk to and offered to the plate; the plot's own presence
      still holds, and a companion leaves when the judge reads that they stay behind.
    - A place before the last plays its danger once, as it first gives what it has (a scene's
      `danger` in the story; `persona story next` answers `danger=true` on a player's own move,
      `PERSONA story_danger place= to= way_on=open`): the dungeon master tells it (`persona
      story narrate <place> danger`), that seat is asked what it does about it, an act is told
      as a stand, and the way on stays offered throughout.
  - Logs: `SCENARIO started .. adventure=free_roam|story beats=<file>`, `SCENARIO story places=
    characters= players= beats=`, the host's `PERSONA story_next`, `story_phase at=place|way` and
    `story_present` lines, and in the day's play log `[story NN] place=|stage= .. reached at_ms=
    after_s=`. Host log lines carry ids and counts, never story text.
  - Not yet: a way whose plate is not ready when the party sets off shows the plate of the place
    left for the whole way; a companion is painted into a place's plate only when that plate is
    still to be made at the arrival, and is not shown on the way; a deed done to someone with
    no words gets no answer from them until the storyteller's next move; a table with pictures
    off cannot play a story (who is there is read from the plate's scan); a
    middle place's danger is put once and does not press on after the ask; a person who holds a
    piece cannot show it (only a hero's look or deed sees one); an answering line is not held
    to what its speaker could know, as a storyteller's goal is; a story has no onward hook for
    its epilogue to give; personas written for a story before the record existed still count as
    the world's people. Tests owed are listed under DEV-12.
- At launch the host's media library is the single resource choke point for generated media; the
  style guide's `Hub` (in `df-rpc-bridge`) takes over when the game moves to the RPC bridge (#1955) (5).
- A placed but idle table charges nothing; only paid work (text, pictures, voice, music) spends credit
  (2).

## Older plans this replaces

Update these under #1917:
- `planning/character-backstory-creation.md`: story cards, tiers and personal hooks are replaced at
  launch by a generated, editable backstory used as flavour only.
- `planning/phone-and-creation.md`: open item 6 (party moves) is replaced by the split party; its
  status line and feature table are stale.
- `planning/gameplay-engine-redesign.md`: the late-join, AFK, pause and session-length sections must
  match the table above (K.21 planned length is replaced by the host ending any time; anyone-can-pause
  in F.7 is replaced by host-only pause plus the X-card).
- `planning/g12-d02-tempo-accessibility-policy.md` and redesign K.19: no reduced-motion mode.
- `planning/remote-play.md` and `planning/client-architecture.md`: the hosted launch path.
