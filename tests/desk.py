"""Offline Chrome smoke test. Uses synthetic data only."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

chrome = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
bars = [[1700000000000+i*86400000, 10, 12, 9, 11, 20] for i in range(150)]
fixture = dict(bars={"X": bars, "Y": bars}, quotes=dict(timestamp=1700000000000,
    item=[dict(thscode=s, last_price=11, price_change_ratio_pct=1) for s in ["X","Y"]]),
    plan=dict(plans=[]), hot=[], news=[])
checks = """
function assert(value){if(!value)throw Error('failed')}
listTest();
function listTest(){
 const mission={roles:['risk'],at:'2026-12-25T15:05:00+08:00',approval:true,reset:'自选已变化',
    due:Date.now()+60000,scope:{schema:1,day:'20261225',next:'20261228',
    rules:{symbols:['X'],min_gain:0.5,max_gain:4,min_position:0.75,min_breadth:0.5}}};
 const board={chief:mission,items:[],captured:mission.at};
 showAgents(board);
 assert(!$('#scope').hidden && $('#scope').textContent.includes('自选已变化') &&
    $('#scope').textContent.includes('待人工确认') && $('#scope').textContent.includes('20261228'));
 mission.due=Date.now()-10;freshness();
 assert($('#scope').textContent.includes('已过期'));
 showAgents({...board,items:[{name:'sentiment',provider:'agy',status:'连续失败冷却',reason:'本次不预留',note:'测试',reserve_tokens:12000}]});
 assert($('#roles').textContent.includes('本次不预留') && $('#roles').textContent.includes('市场情绪'));
 assert($('#roles').textContent.includes('单次预留 12000 Token'));
 showAgents(null);
 document.querySelectorAll('#watch button')[1].click();
 document.querySelector('#ranges button').click();
 draw();assert(count===30 && bars.length===150);
 C.onwheel({preventDefault(){},deltaY:1});assert(count>30);
 drag=[0,end]; C.onpointermove({offsetX:10,offsetY:30,clientX:200}); drag=null;
 assert(end<150);
 draw();assert(ind[25].rsi===50&&ind[25].upper===11);
 setTool("trend");annotate(locate(20,40));annotate(locate(100,80));
 const lineData=JSON.stringify(book.marks);assert(book.marks.length===1);
 $('#bands').click();$('#ema').click();
 const saved=end,zoom=count;
 assert(ind[25].K>ind[25].D && ind[25].D>50 && ind[25].J>ind[25].K && ind[25].atr===3);
 assert(ind[25].dif===0 && ind[25].dea===0 && ind[25].hist===0 && ind[25].slow===11);
 assert(ind[7].K===undefined && ind[12].atr===null);
 for(const name of ['MACD','KDJ9','RSI14','ATR14','关闭']){
   $('#subchart').click();draw();
   assert($('#subchart').textContent.includes(name)&&end===saved&&count===zoom);
   assert($('#ohlc').textContent.includes('EMA26') && $('#ohlc').textContent.includes('BOLL上'));
 }
 $('#clearStudy').click();draw();assert(!$('#ohlc').textContent.includes('EMA26'));
 $('#sma').click();draw();
 update(initial);draw();
 assert(JSON.stringify(book.marks)===lineData);
 $('#undo').click();assert(book.marks.length===0);
 setTool("alarm");annotate({date:bars[90][0],price:12});
 const q={thscode:"Y",volume:1,last_price:12,asof:Date.now()};
 checkAlerts([q],true);checkAlerts([{...q,asof:q.asof+10}],true);
 assert(readBook("Y").marks[0].fired===q.asof);
 assert(end===saved && count===zoom && $('#symbol').textContent==='Y');
 update({...initial,quotes:{...initial.quotes,item:[]}});draw();
 assert(!bars.length && $('#symbol').textContent==='—');
 update(initial);draw();assert(bars.length===150);
 const before={...initial,plan:{...initial.plan,phase:'盘前',quote_state:'awaiting_open'},
    quotes:{timestamp:Date.now(),item:[{thscode:'X',last_price:0,price_change_ratio_pct:0,volume:0,asof:Date.now()}]},
    hot:['保留热榜'],news:[[Date.now(),'保留快讯']]};
 update(before);draw();
 assert($('#phase').textContent.includes('等待有效报价'));
 assert($('#quoteAt').textContent.includes('报价')&&!$('#provenance').open);
 assert($('#price').textContent==='—' && $('#pct').textContent==='—');
 assert($('#hot').textContent.includes('保留热榜') && $('#news').textContent.includes('保留快讯'));
 assert(before.quotes.item[0].last_price===0 && bars.length===150);
 update(initial);draw();
 const ts=Date.parse('2026-01-02T10:00:00+08:00'), when=new Date(ts).toISOString();
 const live={asof:ts,open_price:10,high_price:13,low_price:9,last_price:12,volume:55};
 const [newBars,origin]=activeCandle(bars,live,when,'上午盘','已同步');
 assert(origin==='盘中临时柱'&&newBars.length===151&&bars.length===150);
 const [replaced]=activeCandle(newBars,{...live,last_price:11.5},when,'上午盘','已同步');
 assert(replaced.length===151&&replaced.at(-1)[4]===11.5&&newBars.at(-1)[4]===12);
 assert(activeCandle(bars,{...live,asof:ts-600000},when,'上午盘','已同步')[0]===bars);
 assert(activeCandle(bars,live,when,'上午盘','采集失败')[0]===bars);
 const f={kind:'sample',source:'fixture',asof:'2026-01-01',values:{X:null,Y:null},
 refresh:'冷却至 16:00',checked:'2026-06-12T15:45:00+08:00',last_requested:'2026-06-12T15:00:00+08:00',attempts:0,
 covered:1,total:2,coverage:{net:1,expected:8},levels:{X:{large:{net:90000}}}};
 update({...initial,flows:[f]});draw();
 assert(['本次请求 0','15:00','15:45','冷却至'].every(v=>$('#flows').textContent.includes(v)));
 assert($('#flows').textContent.includes('9.00')&&$('#flows').textContent.includes('—'));
 document.querySelectorAll('#watch button')[1].click();
 assert(!$('#flows').textContent.includes('9.00'));
 const routing={provider:'腾讯',label:'扶摇',overlap:3,reason:'主源日期未落后',checked:'2026-06-11T16:33:00+08:00',
    backup_day:'2026-06-11',matched_day:'2026-06-10',
    attempt:'2026-06-12T10:05:00+08:00',refresh:'刷新未改善，保留原序列'};
 update({...initial,dailySources:{X:routing,Y:routing}});
 const provenance=$('#explain').textContent;
 assert(['开高低收核对 3 日','主源日期未落后','保留原序列','06-11 16:33','06-12 10:05'].every(s=>provenance.includes(s)));
 assert(['备用截至 2026-06-11','最近四价一致 2026-06-10','最新一天未核对','日级延迟未知'].every(s=>provenance.includes(s)));
 const matched={...routing,matched_day:routing.backup_day};
 update({...initial,dailySources:{X:matched,Y:matched}});
 assert($('#explain').textContent.includes('最新一天四价已核对')&&!$('#explain').textContent.includes('最新一天未核对'));
 const per={...f,kind:'本地分时快照',source:'fixture-one',timestamp:1710000000000,values:{X:null}};
 update({...initial,flows:[per,{kind:'本地分时快照',notice:'1 份空记录'}]});
 document.querySelectorAll('#watch button')[0].click();
 assert($('#flows').textContent.includes('fixture-one') && $('#flows').textContent.includes('1 份空记录'));
 document.querySelectorAll('#watch button')[1].click();
 assert(!$('#flows').textContent.includes('fixture-one'));
 document.title='FINS_PASS';
}
"""
html = Path("web/desk.html").read_text().replace("/*DATA*/",json.dumps(fixture)).replace("</script>",checks+"</script>")
with tempfile.TemporaryDirectory() as d:
    page = Path(d)/"test.html"
    page.write_text(html)
    proc = subprocess.run([chrome,"--headless","--no-first-run","--disable-background-networking",
        "--user-data-dir="+d+"/profile","--dump-dom",page.as_uri()],capture_output=True,timeout=30,check=True)
    assert b"<title>FINS_PASS</title>" in proc.stdout,proc.stderr[-1000:]
print("Fins browser tests passed")
