"""Synthetic SDK callbacks only. No credentials, SDK imports, or network."""
import datetime as dt
from pathlib import Path
import sys
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'scripts'))
import tdx_bridge as bridge

class Push(unittest.TestCase):
    def setUp(self):
        self.t = dt.datetime(2026,12,30,10,0,0,tzinfo=bridge.SH)
        self.row = dict(code='600000.SH',price='10',pre_close='9.8',open='10.1',
                        high='10.4',low='9.9',volume='1234',refresh_time='100000',
                        bid1='9.99',bid_vol1='5',ask1='10.01',ask_vol1='7',other='PRIVATE')

    def decode(self, **changes):
        r = {**self.row, **changes}
        return bridge.normalize(dict(ErrorId=0,ResultSets=[dict(ColDes=list(r),Content=[list(r.values())])]),['600000.SH'],self.t)

    def test_units_and_allowlist(self):
        q, = self.decode()
        self.assertEqual(q['volume'],123400)
        self.assertEqual(q['bids'],[[9.99,5]])
        self.assertEqual(q['asks'],[[10.01,7]])
        self.assertEqual(q['asof'],int(self.t.timestamp()*1000))
        self.assertNotIn('PRIVATE',str(q))
        self.assertFalse(self.decode(code='000001.SZ'))

    def test_stale_invalid_and_nontrading(self):
        for t in ['095930','100011','126000','1000000']:
            self.assertFalse(self.decode(refresh_time=t))
        self.assertFalse(self.decode(price='nan'))
        self.assertFalse(self.decode(volume='-1'))
        self.assertFalse(self.decode(low='11'))
        self.assertFalse(bridge.normalize({'ErrorId':13},[],self.t))
