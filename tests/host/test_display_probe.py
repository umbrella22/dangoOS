import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "display_probe", Path(__file__).resolve().parents[2] / "tools/device/display_probe.py"
)
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class DisplayProbeTests(unittest.TestCase):
    def test_input_requires_a_changed_marker_after_read_and_complete_gesture(self):
        lines = ["display.witness id=1 start=1 end=2 bit=0 ok=1",
                 "display.synthetic begin=5 duration_ms=30",
                 "display.route first=6 queued=7 read=8 busy=1 count=4",
                 "display.route first=40006 queued=40007 read=40008 busy=0 count=1",
                 "probe tap clicks=1 bit=1",
                 "display.witness id=2 start=40011 end=40012 bit=0 ok=1",
                 "display.witness id=3 start=40013 end=40014 bit=1 ok=0",
                 "display.witness id=4 start=40015 end=40016 bit=1 ok=1"]
        report = probe.input_report(lines)
        self.assertEqual(report["samples"][0]["response_us"], 40010)
        self.assertEqual(report["busy_reads"], 1)
        self.assertEqual(report["failed_witnesses"], 1)
        for bad in [lines[:-1], lines + lines[-1:], lines[:2]+lines[3:],
                    lines[:4]+lines[5:], lines[1:]]:
            with self.assertRaises(ValueError):
                probe.input_report(bad)

    def test_slow_consecutive_frames_are_retained_and_usb_backlog_is_excluded(self):
        text = "\n".join([
            "display.frame id=99 kind=slide start=1 end=999999 te=0",
            "display.cost id=99 bytes=1 pack=1 transfer=1 pixel=2 offset=0",
            "HOST measure_begin",
            "display.frame id=1 kind=slide start=100 end=300100 te=0",
            "display.cost id=1 bytes=1 pack=1 transfer=1 pixel=200 offset=0",
            "display.frame id=2 kind=slide start=300200 end=650100 te=0",
            "display.cost id=2 bytes=1 pack=1 transfer=1 pixel=300300 offset=0",
        ])
        with tempfile.TemporaryDirectory() as directory:
            log, output = Path(directory)/"run.log", Path(directory)/"run.json"
            log.write_text(text)
            probe.analyze(log,output)
            result = json.loads(output.read_text())
        slide = result["scenarios"]["slide"]
        self.assertEqual(slide["total_us"]["n"],2)
        self.assertEqual(slide["completion_interval_us"]["p50"],350000)
        self.assertIsNone(slide["fifo_errors"])

    def test_failed_frames_extend_the_success_interval_and_recovered_fifo_errors_count(self):
        text = "\n".join(
            line
            for ident, kind, ok, retries, fifo in [
                (1, "home", "true", 0, 0), (2, "home", "false", 1, 2),
                (3, "home", "true", 1, 1), (4, "screen", "true", 0, 0),
                (5, "home", "true", 0, 0), (7, "home", "true", 0, 0),
            ]
            for line in (
                f"display.frame id={ident} kind={kind} start={100*ident} end={100*ident+50} te=0 ok={ok} retries={retries} fifo={fifo}",
                f"display.cost id={ident} bytes=8 windows=1 pack=1 transfer=1 pixel={100*ident+20} offset=0",
            )
        )
        with tempfile.TemporaryDirectory() as directory:
            log, output = Path(directory)/"run.log", Path(directory)/"run.json"
            log.write_text(text)
            probe.analyze(log, output)
            home = json.loads(output.read_text())["scenarios"]["home"]
        self.assertEqual(home["completion_interval_us"], {"n":1, "min":200, "p50":200, "p95":200, "max":200})
        self.assertEqual((home["successful_frames"], home["failed_frames"]), (4, 1))
        self.assertEqual((home["retries"], home["fifo_errors"]), (2, 3))

    def test_busy_share_excludes_current_upload_and_reports_missing_records(self):
        text = "\n".join([
            "[INFO] display.busy begin=100 end=200",
            "[INFO] display.busy begin=260 end=340",
            "[INFO] display.frame id=1 kind=screen rgb888=true ok=true start=260 end=340 te=10",
            "[INFO] display.cost id=1 bytes=100 direct=0 windows=1 pack=5 transfer=70 pixel=300 offset=0",
            "[INFO] display.input id=1 first=150 last=220 read=250 count=3",
            "[INFO] display.frame id=2 kind=screen rgb888=true ok=true start=400 end=500 te=0",
            "[INFO] display.cost id=3 bytes=100 pack=5 trans",
        ])
        with tempfile.TemporaryDirectory() as directory:
            log, output = Path(directory)/"run.log", Path(directory)/"run.json"
            log.write_text(text)
            probe.analyze(log,output)
            result = json.loads(output.read_text())
        screen = result["scenarios"]["screen"]
        self.assertEqual(screen["busy_wait_us"]["p50"],50)
        self.assertEqual(screen["input_oldest_us"]["p50"],150)
        self.assertEqual(screen["input_latest_us"]["p50"],80)
        self.assertEqual(screen["busy_latency_share"]["p50"],.333)
        self.assertEqual(result["unpaired_frames"],[2])
        self.assertEqual(len(result["incomplete_lines"]),1)


class CanvasProbeTests(unittest.TestCase):
    @staticmethod
    def ack(i, t):
        return f'display.ack id={i} q={t} take={t+6} copy={t+7} end={t+10}'

    @staticmethod
    def scan(i, t, ok=1):
        return (f'display.scan id={i} start={t+8} te=5 sync=edge end={t+24} '
                f'ok={ok} bytes=100 spi=8 retry=1 fifo=1')

    def test_two_clocks_join_by_id_through_wrap_and_keep_failed_elapsed(self):
        last = 2**32-1
        report = probe.canvas_report([
            self.ack(last, 0), self.scan(last, 0), self.scan(0, 20), self.ack(0, 20),
            self.ack(1, 40), self.scan(1, 40, 0), self.ack(2, 40050), self.scan(2, 40050),
        ])
        self.assertEqual(report['unpaired'], [])
        self.assertEqual(report['ack_gaps'], 0)
        self.assertEqual(report['failures'], 1)
        self.assertEqual((report['retries'], report['fifo_errors']), (4, 4))
        self.assertEqual(report['slow_acks'][0]['previous_scan']['id'], 1)
        stats = report['stages']
        self.assertEqual(stats['completion_interval_us']['n'], 2)
        self.assertEqual(stats['completion_interval_us']['max'], 40030)
        for key, value in dict(queue_us=6, copy_us=1, resume_us=3, plane_queue_us=1,
                               te_us=5, upload_us=11, spi_us=8, after_upload_us=2).items():
            self.assertEqual(stats[key]['p50'], value)

    def test_unpaired_gaps_and_bad_records_are_not_counted_as_zero(self):
        report = probe.canvas_report([
            self.ack(0, 0), self.scan(0, 0), self.ack(2, 40), self.scan(3, 60),
            self.ack(4, 80).replace('take=86', 'take=7'), 'display.scan id=4 start=90',
        ])
        self.assertEqual(report['unpaired'], [2, 3])
        self.assertEqual(report['invalid_lines'], [5, 6])
        self.assertEqual(report['ack_gaps'], 1)
        self.assertEqual(report['stages']['completion_interval_us'], {'n': 0})
        self.assertEqual(report['stages']['ack_interval_us'], {'n': 0})
        self.assertIsNone(probe.canvas_report(['display.cost id=4']))

    def test_rejects_mixed_runs_and_reversed_clocks(self):
        for lines in ([self.ack(1, 0)] * 2, [self.ack(2, 0), self.ack(3, 2)],
                      [self.ack(1, 30), self.scan(1, 0)], [self.scan(1, 0), self.scan(2, 2)]):
            with self.assertRaises(ValueError):
                probe.canvas_report(lines)


if __name__ == "__main__":
    unittest.main()
