"""Gap arithmetic is independent of a running service or the host's power logs."""
import datetime as dt
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import gap_report as gaps


class PowerIntervals(unittest.TestCase):
    def samples(self,*offsets):
        return [dict(at=100.25+n,online=True,power="ac" if n==0 else "battery") for n in offsets]

    def test_bucket_boundaries_duplicate_and_late_close(self):
        items=self.samples(0,0.5,59.99,120,180,86410,90000)
        with patch.object(gaps,"events") as reader:
            result=gaps.details(items)
            reader.assert_not_called()
        self.assertEqual(result["missing"],1437)
        first,last=result["intervals"]
        self.assertEqual(first["missing"],1)
        self.assertEqual(first["first_missing"],160.25)
        self.assertEqual(first["end_exclusive"],220.25)
        self.assertEqual(last["end_exclusive"],86500.25)
        self.assertEqual(last["missing"],1436)
        # A probe more than two minutes after the deadline cannot add new buckets.
        late=gaps.details(self.samples(0,86399,86590))
        self.assertEqual(late["intervals"][-1]["missing"],0)
        self.assertIsNone(late["intervals"][-1]["first_missing"])
        self.assertEqual(gaps.details(self.samples(0,120,60))["state"],"clock_reversal")

    def test_raw_power_messages_never_escape(self):
        day="2026-12-28"
        moment=dt.datetime.fromisoformat(day+"T23:58:00+08:00").timestamp()
        slept=gaps.parse_event(f"{day} 23:58:03 +0800 Sleep  Clamshell Sleep PRIVATE Using Batt")
        wake=gaps.parse_event("2026-12-29 00:01:00 +0800 DarkWake Maintenance PRIVATE Using AC")
        self.assertEqual(slept,(moment+3,"clamshell","battery"))
        self.assertEqual(wake,(moment+180,"wake","ac"))
        self.assertIsNone(gaps.parse_event("arbitrary PRIVATE text"))
        self.assertIsNone(gaps.parse_event(f"{day} 21:00:01 +0800 Assertions PRIVATE"))
        self.assertIsNone(gaps.parse_event(f"{day} 27:00:01 +0800 Sleep PRIVATE"))
        with patch.object(gaps,"events",return_value=[slept,wake,(moment+300,"idle","unknown")]):
            points=[dict(at=moment,power="PRIVATE"),dict(at=moment+181,power="ac")]
            result=gaps.details(points,include_sleep=True)
        one,=result["intervals"]
        self.assertEqual(one["power_before"],"unknown")
        self.assertEqual(one["wake_events"],1)
        self.assertEqual(len(one["sleep_events"]),1)
        self.assertEqual(one["sleep_events"][0]["kind"],"clamshell")
        self.assertNotIn("PRIVATE",json.dumps(result))

    def test_power_evidence_is_optional_and_never_fills_gaps(self):
        with patch.object(gaps,"events") as read:
            self.assertEqual(gaps.details(self.samples(0,61),include_sleep=True)["sleep"],"no_gaps")
            read.assert_not_called()
            for value,state in ((None,"unavailable"),([],"no_records")):
                read.return_value=value
                result=gaps.details(self.samples(0,3600),include_sleep=True)
                self.assertEqual((result["missing"],result["sleep"]),(59,state))
                self.assertNotIn("wake_events",result["intervals"][0])


if __name__=="__main__":unittest.main()
