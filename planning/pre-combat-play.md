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
  - Logs: `SCENARIO started .. adventure=free_roam|story beats=<file>`, `SCENARIO story places=
    characters= players= beats=`, the host's `PERSONA story_next`, `story_phase at=place|way` and
    `story_present` lines, and in the day's play log `[story NN] place=|stage= .. reached at_ms=
    after_s=`. Host log lines carry ids and counts, never story text.
  - Not yet: a stage of the way has no plate made ahead for this party (`way-<stage>` plates are not
    keyed to a party), so a stage keeps the picture of the place just left until its frame watch
    paints; a hero's deed calls no check or dice roll in a story; a table with pictures off cannot
    play a story (who is there is read from the plate's scan). Tests owed are listed under DEV-12.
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
