"""A newly added stock should be usable before the next collector batch."""
import datetime as dt
import json
from contextlib import chdir
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'scripts'))
import stock_profile as cache
import tdx_query as query


class Profiles(unittest.TestCase):
    def test_private_atomic_cache_and_independent_expiry(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)
            slot=root/'state/watch'
            symbol='300188.SZ'
            now=dt.datetime(2026,12,30,16,0,tzinfo=query.SH)
            old=[[100,10,11,9,10,1000]]
            with chdir(root):
                (root/'fins.toml').write_text('symbols=["300188.SZ"]')
                cache.store(symbol,dict(day=old,groups=[['行业','软件']],minute=old),now)
                self.assertEqual(cache.cached(symbol,'day',now),old)
                self.assertIsNone(cache.cached(symbol,'minute',now+dt.timedelta(days=1)))
                self.assertEqual(cache.path_for(symbol).stat().st_mode&0o777,0o600)
                cache.store(symbol,dict(day=[[99]],groups=[]),now+dt.timedelta(hours=1))
                self.assertEqual(cache.read(symbol)['day'],old)
                self.assertEqual(cache.read(symbol)['groups'],[['行业','软件']])
                self.assertNotIn('flows',cache.read(symbol))
                with self.assertRaises(ValueError):
                    cache.store('600000.SH',dict(day=old),now)
                with self.assertRaises(ValueError):
                    cache.path_for('../secrets')
                (slot/'300188.SZ.json').write_text(json.dumps(dict(symbol='600000.SH',schema=1,day=old)))
                self.assertEqual(cache.read(symbol),{})

    def test_preopen_history_is_not_a_live_quote(self):
        t=dt.datetime(2026,12,31,9,5,tzinfo=query.SH)
        at=t.replace(day=30,hour=9,minute=31)
        series=[[int((at+dt.timedelta(minutes=i+(90 if i>=120 else 0))).timestamp()*1000)] for i in range(240)]
        self.assertEqual(cache.completed_session({"minute":series},t),"20261230")
        self.assertIsNone(cache.completed_session({"minute":series},t.replace(hour=10)))
        self.assertIsNone(cache.completed_session({"minute":series[:-1]},t))
        raw=dict(Date=["20261230","20261231"],Time=["0","0"],Open=[10,10],High=[11,10],Low=[9,10],Close=[10,10],Volume=[300,0])
        self.assertEqual(len(query.completed_daily(raw,t)),1)

    def test_partial_sources_do_not_erase_history(self):
        class Mock:
            @staticmethod
            def _tdx():
                return Mock
            @staticmethod
            def _clean(value):
                return value
            @staticmethod
            def get_his_dats(code,start,end,period,*args):
                if period=='1m':
                    return None
                return dict(Date=["20261230"],Time=["0"],Open=[10],High=[11],Low=[9],Close=[10],Volume=[1000])
            @staticmethod
            def get_exday_data(*args):
                return []
        with patch.object(query,'query',return_value=[]):
            result=query.profile(Mock,'300188.SZ','20261230')
            self.assertEqual(len(result['day']),1)
            self.assertNotIn('minute',result)
