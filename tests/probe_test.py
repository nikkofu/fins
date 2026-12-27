import http.client
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import soak


class Probe(unittest.TestCase):
    def test_loopback_only_and_bounded(self):
        data={"build":"1234abcd5678","status":"已同步","due":300000,
              "quotes":{"ticker":"private"}}
        payload=json.dumps(data).encode()
        with patch.object(soak.http.client,"HTTPConnection") as factory, patch.object(soak.time,"time",return_value=60):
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
