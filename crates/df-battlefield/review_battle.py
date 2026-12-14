"""Export a local TV host log to a chronological CSV. Python 3.10+, no packages."""
from __future__ import annotations
import argparse
from bisect import bisect_left
import csv
import re
from collections import Counter
from pathlib import Path
import sys

FIELDS = re.compile(r"(?:^|\s)([a-zA-Z0-9_]+)=([^\s]+)")


def read_log(path):
    with path.open("rb") as f:
        encoding = "utf-16" if f.read(2) in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig"
    with path.open(encoding=encoding, errors="replace") as f:
        for i, line in enumerate(f, 1):
            _, sep, message = line.partition("BATTLE ")
            if not sep:
                continue
            head = message.split(" ", 2)
            if head[0] not in ("vfx", "audio", "action_span", "motion", "rule_event"):
                continue
            fields = dict(FIELDS.findall(message))
            yield i, head[0], head[1], fields


def collect(path, requested=None):
    rows, streams, warnings = [], {}, Counter()
    for line, source, phase, f in read_log(path):
        recipe = f.get("recipe", "")
        if recipe.startswith("review:"):
            _, session, epoch, number, kind, piece = recipe.split(":")
            key = (session, int(epoch))
            stream = streams.setdefault(key, [])
            detail = f["part"]
            if int(piece):
                if not stream or int(number) != stream[-1]["end"]+1 or kind != stream[-1]["kind"]:
                    warnings["orphaned continuations"] += 1
                    continue
                stream[-1]["detail"] += detail
                stream[-1]["end"] = int(number)
            else:
                stream.append(dict(line=line, kind=kind, detail=detail, fields=f,
                                   start=int(number), end=int(number)))
        elif source in ("action_span","rule_event") or (source == "motion" and phase == "cue") or "at_ms" in f:
            rows.append((line, source, phase, f))
    if not streams:
        raise SystemExit("No TV review session in this log.")
    key = max((k for k in streams if requested in (None, f"{k[0]}-{k[1]}")),
              key=lambda k: streams[k][-1]["line"], default=None)
    if not key:
        raise SystemExit("Unknown session. Available: " + ", ".join(f"{s}-{e}" for s,e in streams))
    trace = streams[key]
    level = trace[0]["fields"]["level"]
    lo = trace[0]["line"]
    hi = min((v[0]["line"] for k,v in streams.items() if v[0]["line"] > lo), default=sys.maxsize)
    concurrent = any(k != key and v[0]["line"] <= trace[-1]["line"] and v[-1]["line"] >= lo
                     and v[0]["fields"]["level"] == level for k,v in streams.items())
    hi = min(hi, next((i for i,src,_,f in rows if i>trace[-1]["line"] and src=="rule_event" and f.get("seq")=="1"),sys.maxsize))
    if concurrent:
        warnings["overlapping TV sessions, untagged presentation logs excluded"] += 1
    if key[1] and trace[0]["kind"]!="baseline":
        warnings["missing session baseline"] += 1
    last = 0 if key[1] == 0 else trace[0]["start"]-1
    for t in trace:
        if t["start"] != last+1:
            warnings["missing trace records"] += max(1,t["start"]-last-1)
        last=t["end"]

    seen = {int(t["fields"]["seq"]) for t in trace if t["kind"]=="event"}
    spans, cues, output, rules, decisions = {}, {}, [], {}, []
    for line, source, phase, f in rows:
        if not lo <= line <= trace[-1]["line"]:
            continue
        if source == "action_span" and {"after_seq","through_seq","kind","result","actor"} <= f.keys():
            a, b = int(f["after_seq"]), int(f["through_seq"])
            if b<a or b-a>10000:
                warnings["invalid action interval"] += 1
                continue
            decisions.append((line, a, b, f))
            for seq in range(a+1,b+1):
                spans[seq] = (f"{a+1}-{b}", f["actor"], f["kind"], f["result"])
        if source == "rule_event" and "seq" in f and "kind" in f:
            rules[int(f["seq"])] = (line, f["kind"])
        if source == "motion" and "event" in f:
            cues[f["id"]] = int(f["event"])
    def add(line, f, seq, channel, what, detail, stage=""):
        span = spans.get(seq, ("",)*4)
        output.append((int(f["at_ms"]),line, f.get("play_ms",""),stage,seq,*span,channel,what,detail))
    # Rule decisions have no page time. Use the receipt of the first associated
    # event as their display anchor. Keep zero-event decisions explicitly untimed.
    receipt = {int(t["fields"]["seq"]):t["fields"] for t in trace if t["kind"]=="event"}
    for line,a,b,f in decisions:
        first = next((s for s in range(a+1,b+1) if s in receipt),None)
        detail="/".join(k+":"+f[k] for k in ("round","step","reaction","player","choices","target","attack","weapon","spell","feature","option") if k in f)
        if first is not None:
            add(line,receipt[first],first,"host","decision at TV receipt",detail)
        elif a==b and a in receipt:
            output.append((int(receipt[a]["at_ms"]),line,"","",a,"empty",f["actor"],f["kind"],f["result"],"host","untimed decision after cursor",detail))
    travel = {}
    plants = {}
    for t in trace:
        f=t["fields"]
        fields=dict(part.split(":",1) for part in t["detail"].split("/") if ":" in part)
        if t["kind"]=="gap":
            start,stop=int(fields["expected"]),int(fields["received"])
            for seq in range(start,min(stop,start+10000)):
                line,name=rules.get(seq,(t["line"],"unknown"))
                if name in ("turn_end","legendary_window"):
                    add(line,f,seq,"host","hidden event at next receipt",name)
                else:
                    warnings["unexplained feed gaps"]+=1
                    add(line,f,seq,"host","missing from display",name)
            continue
        stage = fields.get("s","") if t["kind"] == "frame" else fields.get("stage","")
        seq = int(f["seq"])
        detail = t["detail"]
        if t["kind"]=="motion" and "cue" in fields:
            cues[fields["cue"]] = seq
        if t["kind"]=="travel":
            travel[fields["id"]] = (seq,float(fields["start"]),float(fields["end"]))
        if t["kind"] in ("plant", "rig_pose") and fields.get("actor") in travel:
            move,start,end = travel[fields["actor"]]
            # The cursor can already include a condition change or reaction.
            # Keep both IDs and allow a final plant on the first frame after arrival.
            stop = end + (100 if t["kind"] == "plant" else 0)
            if start <= float(stage) <= stop and move!=seq:
                detail+=f"/cursor:{seq}"
                seq=move
            if t["kind"] == "plant" and start <= float(stage) <= stop:
                plants.setdefault(f["at_ms"], []).append((move, fields["actor"]))
        add(t["line"],f,seq,"tv",t["kind"],detail,stage)
    if not concurrent:
        for line, source, phase, f in rows:
            if not lo <= line < hi or "at_ms" not in f or f.get("level") != level:
                continue
            seq=int(f["seq"]) if f.get("seq","").isdigit() else 0
            part=f.get("part","")
            if not seq and part.startswith("cue:"):
                seq=cues.get(part[4:].split("/")[0],0)
            if source == "vfx" and f["recipe"] == "perf:frame":
                # This channel stores the number of models in the wire seq
                # and a measurement in duration_ms. Neither is a rule event.
                unit = "fps" if part == "presented-fps" else "us"
                add(line, f, 0, "perf", part, f"models:{seq}/{unit}:" + f["duration_ms"])
            elif source=="vfx":
                add(line,f,seq,source,phase+" "+f["recipe"],part+"/duration:"+f["duration_ms"]+"/hit:"+f["hit"])
            elif source=="audio":
                detail="/".join(k+":"+f[k] for k in ("cause","visual_ms","offset_ms","duration_ms","bus","gain_db","pan") if k in f)
                # Use the actual plant clock, never the nearest sound or
                # latest initiative cursor. Leave simultaneous plants ambiguous.
                if not seq and f.get("cause") == "step":
                    matches = plants.get(f.get("visual_ms"), [])
                    if len(matches) == 1:
                        seq, actor = matches[0]
                        detail += "/plant:" + actor + "/logged_seq:0"
                    elif matches:
                        warnings["simultaneous plants, step left unlinked"] += 1
                add(line,f,seq,source,phase+" "+f["sound"],detail)
    muted = any(r[-2] == "view" and "/audio:muted/" in r[-1] for r in output)
    played = any(r[-3] == "audio" and r[-2].startswith("play ") for r in output)
    if muted and played:
        warnings["audio playback in muted session"] += 1
    elif not muted and not played:
        warnings["no audio playback confirmed"] += 1
    if missing := len(seen-set(spans)):
        warnings["events with no action span (opening or unlinked)"] += missing
    # Link each cue to the first frame callback at or after the reported time.
    # This is a reference for reviewing footage, not a display-latency measurement.
    output.sort()
    frames = [(r[0],dict(p.split(":",1) for p in r[-1].split("/") if ":" in p))
              for r in output if r[-2]=="frame"]
    times = [r[0] for r in frames]
    enriched = []
    for r in output:
        i = bisect_left(times,r[0])
        frame = frames[i][1] if i<len(frames) else {}
        enriched.append((*r,frame.get("n",""),frame.get("submit",""),frame.get("take",""),
                         frame.get("dt",""),frame.get("cpu",""),frame.get("late","")))
    return key, enriched, warnings


def action_rows(rows):
    """One line per rule event, grouped by its owning action. Keep multi-target effects separate."""
    def fields(row):
        return dict(p.split(":", 1) for p in row[11].split("/") if ":" in p)

    grouped, casts, shared = {}, {}, {}
    for row in rows:
        seq = row[4]
        if seq and row[5] != "empty":
            grouped.setdefault(seq, []).append(row)
            if row[10] == "roll":
                roll = fields(row)
                if roll.get("cast", "0") != "0":
                    casts[seq] = (roll["cast"], roll.get("kind", ""))
    # A shared save and a shared damage throw have different owner IDs.
    # Resolve only explicit cast + roll-kind matches with one unique owner.
    for seq, key in casts.items():
        if any(r[10].startswith("start dice.") for r in grouped[seq]):
            shared.setdefault(key, []).append(seq)

    for seq, group in sorted(grouped.items()):
        def matches(prefix):
            return [r for r in group if r[10].startswith(prefix)]

        def stamps(prefix):
            return " ".join(str(r[12]) or "?" for r in matches(prefix))

        cast = casts.get(seq)
        owners = shared.get(cast, [])
        owner = owners[0] if len(owners) == 1 else ""
        roll = next((fields(r) for r in matches("roll")), {})
        events = [r for r in group if r[10] in ("event", "hidden event at next receipt", "missing from display")]
        if not events:
            continue
        first = events[0]
        info = fields(first)
        rolls = [fields(r) for r in matches("dice_screen") if "phase:rolling/" in r[11]]
        off = sum(r.get("inside") != r.get("count") for r in rolls)
        sound = " | ".join(f"{r[10][5:]}@{r[0]}" for r in matches("play "))
        clips = " | ".join(fields(r).get("clip", "-") for r in matches("motion"))
        yield (*first[5:9], seq, info.get("kind", first[11]), info.get("actor", ""),
               "" if info.get("target") == "-" else info.get("target", ""),
               first[0], first[12], clips, stamps("start motion:"),
               stamps("start dice."), stamps("reveal dice."), stamps("shown"),
               " ".join(r[3] for r in matches("landing")), stamps("plant"), sound,
               len(rolls), off, " | ".join(r[11] for r in matches("health")),
               roll.get("mode", ""), roll.get("faces", ""), roll.get("total", ""),
               cast[0] if cast else "", owner, " | ".join(r[11] for r in matches("modifiers")))


def safe(row):
    return ["'" + x if isinstance(x,str) and x.startswith(("=","+","-","@")) else x for x in row]


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log",type=Path)
    parser.add_argument("csv",type=Path)
    parser.add_argument("--session",help="Page and epoch, e.g. 1797216406730-1. Defaults to latest.")
    parser.add_argument("--actions", type=Path, help="Also export a per-event timing sheet grouped by action span.")
    args=parser.parse_args()
    files = [p.resolve() for p in (args.log, args.csv, args.actions) if p is not None]
    if len(files) != len(set(files)):
        parser.error("Input log and output files must have different paths.")
    key,rows,warnings=collect(args.log,args.session)
    with args.csv.open("w",encoding="utf-8-sig",newline="") as f:
        out=csv.writer(f)
        out.writerow("session epoch page_ms log_line play_ms stage_ms seq span actor action result source event detail next_frame submit_ms take frame_dt_ms cpu_ms late_ms".split())
        for row in rows:
            out.writerow([*key, *safe(row)])
    if args.actions:
        with args.actions.open("w", encoding="utf-8-sig", newline="") as f:
            out = csv.writer(f)
            out.writerow(("session epoch span actor action result seq event source_actor target "
                          "receipt_ms receipt_frame clips motion_frames dice_start_frames dice_reveal_frames "
                          "shown_frames planned_landing_stage_ms plant_frames sounds_at_page_ms "
                          "roll_samples partially_or_fully_outside health mode faces total "
                          "area_cast_seq shared_roll_seq modifiers").split())
            for row in action_rows(rows):
                out.writerow([*key, *safe(row)])
    print(f"Session {key[0]}-{key[1]} | {len(rows)} rows | {sum(r[10]=='frame' for r in rows)} frames")
    for msg,n in warnings.items():
        print(f"WARNING {n} {msg}", file=sys.stderr)


if __name__=="__main__":
    main()
