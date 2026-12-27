import http.client
import fcntl
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import soak
import loopback


class Probe(unittest.TestCase):
    def test_loopback_only_and_bounded(self):
        data={"build":"1234abcd5678","status":"已同步","due":300000,
              "quotes":{"ticker":"private"}}
        payload=json.dumps(data).encode()
        with patch.object(loopback.http.client,"HTTPConnection") as factory, patch.object(soak.time,"time",return_value=60), \
                patch.object(loopback,"writer",return_value=True),patch.object(loopback,"matches",return_value=True):
            c=factory.return_value
            stream=c.getresponse.return_value.__enter__.return_value
            stream.getheader.return_value=str(len(payload))
            stream.status=200
            stream.read.return_value=payload
            result=soak.probe()
            self.assertTrue(result["online"])
            self.assertNotIn("private",json.dumps(result))
            factory.assert_called_once_with("127.0.0.1",17861,timeout=5)
            stream.read.assert_called_once_with(len(payload))
            c.close.assert_called_once()
            for code,size in [(302,14),(404,0),(200,5000000),(200,-1)]:
                stream.getheader.return_value=str(size)
                stream.status=code
                self.assertFalse(soak.probe()["online"])
            self.assertEqual(stream.read.call_count,1)
            stream.getheader.return_value="10"
            stream.read.return_value=b"{}"
            self.assertFalse(soak.probe()["online"])
            c.getresponse.side_effect=http.client.IncompleteRead(b"incomplete",999)
            self.assertFalse(soak.probe()["online"])
            self.assertEqual(factory.call_count,7)
            self.assertEqual(c.close.call_count,7)

    def test_working_directory_requires_active_matching_writer(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(loopback.http.client,"HTTPConnection") as client:
            root=Path(tmp)
            data=dict(captured="2026-01-01T18:10:00+00:00",plan=dict(day="20260102",confirmed=False),
                      quotes=dict(item=[{"ticker":"PRIVATE","price":101}]),status="已同步",due=1000,build="123456789abc")
            raw=json.dumps(data).encode()
            response=client.return_value.getresponse.return_value.__enter__.return_value
            response.status=200
            response.getheader.return_value=str(len(raw))
            response.read.return_value=raw
            self.assertIsNone(loopback.metadata(root,1))
            self.assertEqual(list(root.iterdir()),[])
            lock=root/"writer.lock"
            local=root/"20260102.json"
            with lock.open("wb") as writer:
                self.assertIsNone(loopback.metadata(root,1))
                client.assert_not_called()
                fcntl.flock(writer,fcntl.LOCK_EX|fcntl.LOCK_NB)
                self.assertIsNone(loopback.metadata(root,1))
                snapshot=dict(captured=data["captured"],plan=data["plan"],inputs=dict(quotes=data["quotes"]))
                local.write_text(json.dumps(snapshot))
                view=loopback.metadata(root,1)
                self.assertEqual(view["status"],"已同步")
                self.assertNotIn("PRIVATE",json.dumps(view))
                for key,value in (("captured","changed"),("plan",{}),("inputs",dict(quotes={"item":[]}))):
                    local.write_text(json.dumps({**snapshot,key:value}))
                    self.assertIsNone(loopback.metadata(root,1))
                local.write_text(json.dumps(snapshot))
                local.rename(root/"archive")
                local.symlink_to(root/"archive")
                self.assertIsNone(loopback.metadata(root,1))
            self.assertIsNone(loopback.metadata(root,1))

    def test_memory_is_segmented_not_backfilled(self):
        with tempfile.TemporaryDirectory() as tmp:
            log=Path(tmp)/"sample"
            for i,pid in enumerate([None,1,1,2,2]):
                soak.record(log,dict(at=i*60,online=True,sampler_pid=pid,sampler_kib=10+i))
            summary=soak.report(log)
            self.assertEqual(summary["unmeasured_sampler_samples"],1)
            self.assertEqual([v["peak"] for v in summary["sampler_rss_kib"]],[12,14])
            self.assertNotIn("sampler_pid",json.dumps(summary))


if __name__=="__main__":unittest.main()
