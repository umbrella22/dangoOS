#!/usr/bin/env python3
"""Capture display-metrics console records and summarize physical firmware runs.

Uses the normal console, independently of EmbedScope's binary CDC. A synthetic
swipe measures queue-to-pixel-submit latency, not physical finger-to-photon time.
The pixel timestamp is a software DMA submission proxy, not a measured wire edge.
"""
import argparse
import json
import math
import re
import sys
import time
from pathlib import Path


def capture(args):
    from console import Device

    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w") as log:
        class Probe(Device):
            def lines(self, deadline):
                for line in super().lines(deadline):
                    log.write(line + "\n")
                    log.flush()
                    yield line

        device = Probe(args.port, False)
        def command(text):
            log.write(f"HOST command={text}\n")
            response = device.command(text)
            print(response, flush=True)
            return response
        def observe(seconds):
            for _ in device.lines(time.monotonic() + seconds):
                pass
        try:
            command("boot-status")
            command("display-test status")
            if args.audio:
                command("audio-volume 100")
                command("display-test tone play")
                for _ in range(20):
                    observe(.5)
                    if "state=playing" in command("audio-status"):
                        break
                else:
                    raise RuntimeError("test tone did not reach playing; no concurrent run recorded")
            log.write("HOST measure_begin\n")
            log.flush()
            if args.scenario == "home":
                command("display-test page home")
                observe(args.seconds)
            elif args.scenario == "push":
                command("display-test page launcher")
                observe(1)
                for _ in range(args.rounds):
                    for page in ("settings", "launcher"):
                        command("display-test page " + page)
                        observe(.8)
            elif args.scenario == "slider":
                # The caller first opens the slider and supplies its real UI bounds.
                x0, y0, x1, y1 = args.bounds
                for _ in range(args.rounds):
                    for start, end in (((x0,y0),(x1,y1)), ((x1,y1),(x0,y0))):
                        command(f"display-test swipe {start[0]} {start[1]} {end[0]} {end[1]} 500")
                        observe(.15)
            else:
                for text in args.command:
                    command(text)
                    observe(.8)
                observe(args.seconds)
            command("audio-status")
            if args.audio:
                command("audio-stop")
            command("wifi-status")
            command("bt-status")
            command("boot-status")
        finally:
            device.ser.close()
    analyze(args.output, args.output.with_suffix(".json"))


def distribution(values):
    if not values:
        return {"n": 0}
    values = sorted(values)
    def percentile(p):
        index = (len(values)-1)*p
        low, high = math.floor(index), math.ceil(index)
        return round(values[low] + (values[high]-values[low])*(index-low), 3)
    return {"n":len(values), "min":values[0], "p50":percentile(.5), "p95":percentile(.95), "max":values[-1]}


def input_report(lines):
    """One latency probe run. Never attribute a background frame to a tap."""
    events, reads, marks, clicks, seen = [], [], [], [], set()
    failures = 0
    for line in lines:
        tap = re.search(r'probe tap clicks=(\d+) bit=(\d+)', line)
        if tap:
            clicks.append(tuple(map(int, tap.groups())))
        match = re.search(r'display\.(synthetic|route|witness) (.*)', line)
        if not match:
            continue
        kind, body = match.groups()
        fields = dict(re.findall(r'(\w+)=(\d+)(?=\s|$)', body))
        def values(keys):
            try:
                return tuple(int(fields[key]) for key in keys.split())
            except KeyError as exc:
                raise ValueError(f'incomplete {kind} record') from exc
        if kind == 'synthetic':
            start, duration = values('begin duration_ms')
            if duration != 30 or (events and events[-1] >= start):
                raise ValueError('expected isolated 30 ms gestures in increasing order')
            events.append(start)
        elif kind == 'route':
            first, queued, read, busy, count = values('first queued read busy count')
            if not first <= queued <= read or busy > 1 or not count:
                raise ValueError('invalid LVGL trace')
            reads.append((first, queued, read, busy, count))
        else:
            ident, start, end, bit, ok = values('id start end bit ok')
            if ident in seen or start > end or bit > 1 or ok > 1:
                raise ValueError('invalid or duplicate witness')
            seen.add(ident)
            if ok:
                marks.append((start, end, bit, ident))
            else:
                failures += 1
    if not events or clicks != [(i, i % 2) for i in range(1, len(events)+1)]:
        raise ValueError('gesture and application click sequence mismatch')
    if not any(end <= events[0] and bit == 0 for _, end, bit, _ in marks):
        raise ValueError('missing initial black marker')
    samples = []
    for i, start in enumerate(events):
        stop = events[i+1] if i+1 < len(events) else math.inf
        batch = sorted(r for r in reads if start <= r[0] < stop)
        # 0, 10, 20, 30 ms down; one up. LVGL may coalesce reports.
        if sum(r[4] for r in batch) != 5:
            raise ValueError(f'missing or extra samples for click {i+1}')
        last = batch[-1][2]
        marker = min((m for m in marks if last <= m[0] and m[1] < stop and m[2] == clicks[i][1]), default=None)
        if marker is None:
            raise ValueError(f'no successful marker upload for click {i+1}')
        first, queued, read, busy, _ = batch[0]
        begin, end, _, ident = marker
        samples.append(dict(frame=ident, busy=busy, queue_us=queued-first,
                            lvgl_us=read-queued, first_read_us=read-first,
                            dispatch_us=begin-last, upload_us=end-begin,
                            response_us=end-first))
    return {'samples': samples, 'failed_witnesses': failures,
            'busy_reads': sum(row[3] for row in reads), 'reads': len(reads),
            'timings': {k: distribution([row[k] for row in samples])
                        for k in samples[0] if k.endswith('_us')}}


def canvas_report(lines):
    """Join one continuous native run by publication id, never by log order."""
    acks, scans = {}, {}
    required = {"ack": "id q take copy end", "scan": "id start te sync end ok bytes spi retry fifo"}
    invalid = []
    for number, line in enumerate(lines, 1):
        match = re.search(r"display\.(ack|scan) (.*)", line)
        if not match:
            continue
        kind, body = match.groups()
        fields = dict(re.findall(r"(\w+)=([^\s]+)", body))
        try:
            row = {k: fields[k] if k == 'sync' else int(fields[k]) for k in required[kind].split()}
        except (KeyError, ValueError):
            invalid.append(number)
            continue
        ident = row['id']
        target = acks if kind == 'ack' else scans
        if ident in target:
            raise ValueError(f'duplicate canvas {kind} id={ident}; analyze one run at a time')
        valid = (0 <= ident < 2**32 and all(v >= 0 for k, v in row.items() if k != 'sync'))
        if kind == 'ack':
            valid &= row['q'] <= row['take'] <= row['copy'] <= row['end']
        else:
            valid &= (row['start'] + row['te'] <= row['end'] and row['ok'] in (0, 1)
                      and row['sync'] in ('edge', 'timeout', 'skip'))
        if not valid:
            invalid.append(number)
            continue
        target[ident] = row
    if not (acks or scans or invalid):
        return None

    # ACK and upload run on different cores. Both must follow the copy, but
    # neither ACK-before-start nor ACK-before-end is a required ordering.
    for ident in acks.keys() & scans.keys():
        if acks[ident]['copy'] > scans[ident]['start']:
            raise ValueError(f'upload precedes copy id={ident}')
    samples = {k: [] for k in ('app_gap_us', 'queue_us', 'copy_us', 'resume_us',
                               'ack_interval_us', 'after_upload_us', 'plane_queue_us',
                               'te_us', 'upload_us', 'spi_us', 'bytes', 'completion_interval_us')}
    slow = []
    gaps = 0
    previous = None
    for ident, ack in acks.items():
        samples['queue_us'].append(ack['take'] - ack['q'])
        samples['copy_us'].append(ack['copy'] - ack['take'])
        samples['resume_us'].append(ack['end'] - ack['copy'])
        if previous is not None:
            if ident != (previous['id'] + 1) % 2**32:
                gaps += 1
            else:
                if ack['q'] < previous['end']:
                    raise ValueError(f'non-monotonic publications id={ident}')
                dt = ack['end'] - previous['end']
                samples['ack_interval_us'].append(dt)
                samples['app_gap_us'].append(ack['q'] - previous['end'])
                prior = scans.get(previous['id'])
                if prior and prior['ok'] and ack['q'] <= prior['end'] <= ack['take']:
                    # Includes any bookkeeping before the lease is actually released.
                    samples['after_upload_us'].append(ack['take'] - prior['end'])
                if dt > 40000:
                    slow.append({'id': ident, 'interval_us': dt, 'ack': ack, 'previous_scan': prior})
        previous = ack

    last_success = previous = None
    for ident, scan in scans.items():
        if previous is not None:
            if scan['start'] < previous['end']:
                raise ValueError(f'overlapping plane jobs id={ident}')
            if ident != (previous['id'] + 1) % 2**32:
                last_success = None
        previous = scan
        if not scan['ok']:
            continue
        if last_success is not None:
            samples['completion_interval_us'].append(scan['end'] - last_success)
        last_success = scan['end']
        if ident in acks:
            samples['plane_queue_us'].append(scan['start'] - acks[ident]['copy'])
        samples['te_us'].append(scan['te'])
        samples['upload_us'].append(scan['end'] - scan['start'] - scan['te'])
        samples['spi_us'].append(scan['spi'])
        samples['bytes'].append(scan['bytes'])
    return {
        'acks': len(acks), 'scans': len(scans), 'ack_gaps': gaps,
        'unpaired': sorted(acks.keys() ^ scans.keys()), 'invalid_lines': invalid,
        'failures': sum(not s['ok'] for s in scans.values()),
        'retries': sum(s['retry'] for s in scans.values()),
        'fifo_errors': sum(s['fifo'] for s in scans.values()),
        'sync': {mode: sum(s['sync'] == mode for s in scans.values())
                 for mode in ('edge', 'timeout', 'skip')},
        'slow_acks': slow, 'stages': {k: distribution(v) for k, v in samples.items()},
    }


def analyze(path, output):
    frames, costs, inputs, busy, renders = {}, {}, {}, [], []
    incomplete = []
    lines = path.read_text().splitlines()
    if "HOST measure_begin" in lines:
        lines = lines[lines.index("HOST measure_begin")+1:]
    # Older captures predate the explicit marker; their first scenario command
    # follows the identity/status ACKs, which drain preserved USB log backlog.
    else:
        for index,line in enumerate(lines):
            if line.startswith("HOST command=display-test ") and not line.endswith(" status"):
                lines = lines[index:]
                break
    for line in lines:
        match = re.search(r"display\.(frame|cost|input|busy|render) (.*)",line)
        if not match:
            continue
        kind, body = match.groups()
        fields = dict(re.findall(r"(\w+)=([\w.-]+)",body))
        fields = {k: int(v) if v.isdigit() else v for k,v in fields.items()}
        required = {"frame":("id","start","end","kind","te"),"cost":("id","bytes","pack","transfer","pixel","offset"),"input":("id","first","last","read","count"),"busy":("begin","end"),"render":("kind","end","us")}[kind]
        if not all(key in fields for key in required):
            incomplete.append(line)
            continue
        if kind == "busy": busy.append(fields)
        elif kind == "render": renders.append(fields)
        else: {"frame":frames,"cost":costs,"input":inputs}[kind][fields["id"]] = fields
    result = {"log":str(path), "pixel_timestamp":"software DMA submission proxy", "incomplete_lines":incomplete, "unpaired_frames":sorted(set(frames)^set(costs)), "scenarios":{}}
    canvas = canvas_report(lines)
    if canvas is not None:
        result['canvas'] = canvas
    for kind in ("home","screen","slide"):
        data = [frame for frame in frames.values() if frame["kind"] == kind]
        if not data: continue
        series = {key:[] for key in ("total_us","te_us","pack_us","transfer_us","bytes","direct_bytes","windows","pack_transfer_ratio","completion_interval_us","input_oldest_us","input_latest_us","input_to_read_us","busy_wait_us","busy_latency_share","render_us")}
        previous_id, last_success = None, None
        successes = 0
        for frame in data:
            if previous_id is not None and frame["id"] != (previous_id + 1) % (1 << 32):
                last_success = None
            previous_id = frame["id"]
            # Logs predating the ok field reported completions as successes.
            ok = frame.get("ok", "true") in ("true", 1)
            if ok:
                successes += 1
                if last_success is not None:
                    series["completion_interval_us"].append(frame["end"] - last_success)
                last_success = frame["end"]
            cost = costs.get(frame["id"])
            if cost is None:
                continue
            for key,value in (("total_us",frame["end"]-frame["start"]),("te_us",frame["te"]),("pack_us",cost["pack"]),("transfer_us",cost["transfer"]),("bytes",cost["bytes"]),("direct_bytes",cost.get("direct",0)),("windows",cost.get("windows",0))): series[key].append(value)
            if cost["transfer"]: series["pack_transfer_ratio"].append(cost["pack"]/cost["transfer"])
            trace = inputs.get(frame["id"])
            if ok and trace and trace["first"] <= trace["read"] <= cost["pixel"]:
                oldest,latest = cost["pixel"]-trace["first"],cost["pixel"]-trace["last"]
                overlap = sum(max(0,min(interval["end"],trace["read"])-max(interval["begin"],trace["first"])) for interval in busy)
                series["input_oldest_us"].append(oldest)
                series["input_latest_us"].append(latest)
                series["input_to_read_us"].append(trace["read"]-trace["first"])
                series["busy_wait_us"].append(overlap)
                if oldest: series["busy_latency_share"].append(overlap/oldest)
        series["render_us"] = [r["us"] for r in renders if r["kind"]==kind]
        report = {key:distribution(values) for key,values in series.items()}
        report.update(successful_frames=successes, failed_frames=len(data)-successes)
        for field, key in (("retries", "retries"), ("fifo", "fifo_errors")):
            # Older firmware did not report recovered failures.
            report[key] = sum(frame[field] for frame in data) if all(field in f for f in data) else None
        result["scenarios"][kind] = report
    output.write_text(json.dumps(result,indent=2)+"\n")
    summary = {"output":str(output),"frames":len(frames),"unpaired":len(result["unpaired_frames"]),"incomplete":len(incomplete)}
    if canvas is not None:
        summary['canvas'] = {key: canvas[key] for key in ('acks', 'scans', 'failures', 'unpaired', 'invalid_lines')}
    print(json.dumps(summary, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action",required=True)
    run = sub.add_parser("capture")
    run.add_argument("--port",required=True)
    run.add_argument("--output",type=Path,required=True)
    run.add_argument("--scenario",choices=("home","push","slider","commands"),default="commands")
    run.add_argument("--rounds",type=int,default=10)
    run.add_argument("--seconds",type=float,default=10)
    run.add_argument("--command",action="append",default=[])
    run.add_argument("--bounds",type=int,nargs=4)
    run.add_argument("--audio",action="store_true",help="play the prepared test WAV during this run")
    latency = sub.add_parser("latency", help="validate one 30 ms marker probe run")
    latency.add_argument("log",type=Path)
    report = sub.add_parser("analyze")
    report.add_argument("log",type=Path)
    report.add_argument("--output",type=Path,required=True)
    args = parser.parse_args()
    if args.action=="capture":
        if args.scenario=="slider" and args.bounds is None: parser.error("slider needs --bounds x0 y0 x1 y1 from the actual UI tree")
        capture(args)
    elif args.action == "latency":
        print(json.dumps(input_report(args.log.read_text().splitlines()), indent=2))
    else: analyze(args.log,args.output)


if __name__=="__main__": main()
