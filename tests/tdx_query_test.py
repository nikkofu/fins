"""Provider-free checks of intraday fields, gaps and auction filtering."""
import sys
from pathlib import Path
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from tdx_query import bars, trades, flow_shares


class Query(unittest.TestCase):
    def test_session_and_units(self):
        raw=dict(Date=["20261230"]*2,Time=["113000","130100"],Open=[10,10],High=[11,11],
                 Low=[9,9], Close=[10,11],Volume=[1200,3500])
        series=bars(raw,"20261230",False)
        self.assertEqual(series[1][5],3500)
        self.assertEqual(series[1][0]-series[0][0],91*60000)
        self.assertEqual(bars(raw,"20261231",False),[])
        for times in [["113000","120100"],["113000","113000"],["113000"]]:
            with self.assertRaises(ValueError):
                bars(dict(raw,Time=times),"20261230",False)

    def test_ticks_reject_nontrades(self):
        raw=dict(Time=["091501","092501","093002","093003","150001","152958"],
                 Price=["10.2"]*6,Volume=[100,1,3,0,25,100],BSFlag=[8,2,0,1,2,5])
        self.assertEqual(trades(raw),[["15:00:01",10.2,25],["09:30:02",10.2,3],["09:25:01",10.2,1]])
        with self.assertRaises(ValueError):
            trades(dict(raw,Price=["nan"]*6))

    def test_flow_percentages_ignore_active_subsets_and_scale(self):
        d = {"Time":["0931"], "大主买":[9000000]}
        for level,buy,sell in zip(("特大","大","中","小"),(5,3,1,1),(1,3,3,3)):
            d[level+"买入"]=[buy]
            d[level+"卖出"]=[sell]
        self.assertEqual(flow_shares(d)[0],["09:31","特大单",50.,10.])
        self.assertEqual(flow_shares(dict(d,Time=["1300"]))[0][0],"13:00")
        scaled={k:[v[0]*10000] if k!="Time" else v for k,v in d.items()}
        self.assertEqual(flow_shares(d),flow_shares(scaled))
        for invalid in [{"大买入":[50]}, {"中卖出":[-1]}, {"Time":["1201"]}, {"小卖出":[]}]:
            with self.assertRaises(ValueError):
                flow_shares({**d,**invalid})
