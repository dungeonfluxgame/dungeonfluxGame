# Story play: follow-up list

Open items from the phone playthrough of the sampler story The Bell Before Dusk on 2026-12-07
(build 1d587602, one player, host on 7878). The sampler plays from the lobby to its ending; this
list is what did not work or was not tested. Update the Status column as items close, and remove
the file when the list is empty.

Status values: `in fix round 9` (with the worker now), `fixed in round N; test live`, `open` (not started), `blocked` (waiting on
something outside the code), `done`.

## Does not work yet

| # | Item | What was seen | Status |
|---|------|---------------|--------|
| 1 | Custom story | The plot was refused twice (`NARRATIVE plot_failed`: a character id named a hidden part) and the phone said "The story could not be written. Pick again." The retry is not told why the first try was refused. | fixed in round 8 (8306750f); test live |
| 2 | Missed roll | A roll that is not tapped is given up after about 31 minutes ("The roll didn't go through"), but the Roll card stays on the phone; a later tap rolls a dead check that belongs to no deed. Owner: the wait itself is bad UX. | in fix round 9 (Roll button on every tab, TV "Waiting for <hero>", DM nudges at 20 s and 60 s, the moment passes at 120 s) |
| 3 | Repeated answers | A question already answered keeps being answered again: the ferryman gave the same reply five times, Sylvi twice, and the Wizard repeated the captain's line after a change of place. | done (run 7: repeats refused, the Wizard's first line is his own) |
| 4 | Wrong narration after a find | Twice the DM line described the clapper when the purse had just been found or worked out, and once added what was still to be worked out (a hint). | done (run 7) |
| 5 | Refused answers | When a character's line would give away a secret too early, the re-ask repeats the same request, so the player can get "No answer came to that." | done (run 7: `keep_back` re-ask gave a clean line) |
| 6 | Addressing by role | "Mender, ..." went to the ferryman; the mender is shown only as "the Braided Woman". | fixed in round 8; test live |
| 7 | After the ending: stale chip | The TV lobby keeps the "Wren's turn" chip after the story closes. | fixed in round 8; test live |
| 8 | After the ending: no ending card | The TV shows the epilogue line for about 34 s and then the lobby; there is no ending card. | fixed in round 8; test live |
| 9 | Companions | People who agree to come along do not appear at the next place. | partly done (run 7: Sylvi joined and was with the party at the tower); the landing not yet seen |
| 10 | Story does not start without a picture | With the image service out of quota the first place picture failed, the story did not start, and the phone went back to the lobby with no word why. | fixed in round 8 (stand-in plate); test live |
| 11 | A spoken question found a thing | Asking the judge whether the bell was in the crate marked the bell as seen, with a close-up, though nobody opened the crate; the judge had no way to know. | fixed in round 8 (the clue rule); test live; open (a knowledge check on seat answers) |
| 12 | The ending leaves the main question open | The epilogue said the charge against Sylvi and the judge's ruling were "still to be decided", though the reeve had confessed before the judge. | fixed in round 8; test live |
| 22 | A move deed skips the check | A climb along a high ledge and a climb down a dark stair were read as moves and narrated with no check. | in fix round 9 |
| 23 | Words said three times | A deed with three sentences of speech was captioned and answered once per sentence. | in fix round 9 |
| 24 | The hook is not common knowledge | The knowledge judge refused lines about what the hook had told the whole square, so only the player spoke first. | in fix round 9 |

## Not tested

| # | Item | Why | Status |
|---|------|-----|--------|
| 13 | Voice and music | Both are switched off in the stored settings. | open (test after round 8) |
| 14 | Two or more players | Every run so far had one seat. | open (test after round 8) |
| 15 | Rolled story B | Only rolled story A was tried; its plot and cast were written, then it stopped at item 10. | open |
| 16 | New pictures | The image service hit its usage limit near the end of the run: the last seven pictures failed and the existing one stayed up. New places have no pictures until the limit resets. | blocked (image quota) |
| 17 | Spells | Wren is a cleric and no spell was cast in the story. | done (run 7: Light in a deed, Investigation DC 10, a clue found) |
| 18 | Using carried items | The kit is dealt at the start; no item was used in a deed. | done (run 7: parchment and calligrapher's supplies) |
| 19 | DM hints when the party stalls | The party never stalled, so no hint was given. Hints must nudge and never solve. | open (test after round 8) |
| 20 | The danger at the river landing | The story writes the river's first wrong turn into the landing; it did not play in this run. | partly done (run 7: the opening danger played, `[danger 05]`); the landing not yet reached |
| 21 | Scheduled picture updates at the last place | All seven failed on the image quota. | blocked (image quota) |

## Smaller findings

- `guardcaptain1` is listed as present in the tower but is not in its picture or the Talk list.
- The phone page keeps old "Your hero" regions in its page structure after screen changes.
- A first start with a new cast is slow (668 s to the first ask in run 5, against 101 s with the cast
  kept). Shipping the sampler's five cast personas with the game is about half a day of work and is
  not decided.

## Decisions waiting on the owner

- Ship the sampler's cast personas and reference portraits as assets.
- Whether play may keep rewriting tracked persona files and `assets/playground/persona/story.json`.
- Turn voice and music on for the next test run.
- Remove the stale seat 2 record (Kaelen, shown as AWAY in the lobby).
