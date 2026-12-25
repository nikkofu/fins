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
