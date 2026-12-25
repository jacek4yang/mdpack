"""Real editor probe. Run with system Python (python3-uno installed)."""
import argparse, subprocess, time, shutil, sys, zipfile
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("mdpack", type=Path)
parser.add_argument("workdir", type=Path)
a = parser.parse_args()
binary = a.mdpack.resolve()
root = a.workdir.resolve()
root.mkdir(parents=True, exist_ok=True)
md = root / "fixture.md"
md.write_text("# Research\n\nReplace this sentence.\n\nKeep **this** original block.\n", encoding="utf-8")
subprocess.run([str(binary), "docx", str(md), "--portable"], check=True)

# Connect to a fresh headless LibreOffice instance and save a real edit.
probe = root / "office.py"
probe.write_text("""
import sys, time, uno
from com.sun.star.beans import PropertyValue
from pathlib import Path
def prop(name,value):
    p=PropertyValue();p.Name=name;p.Value=value;return p
ctx=uno.getComponentContext()
resolver=ctx.ServiceManager.createInstanceWithContext('com.sun.star.bridge.UnoUrlResolver',ctx)
for _ in range(40):
    try:
        remote=resolver.resolve('uno:socket,host=127.0.0.1,port=20125;urp;StarOffice.ComponentContext')
        break
    except Exception:time.sleep(.5)
else:raise RuntimeError('LibreOffice UNO connection not available')
desktop=remote.ServiceManager.createInstanceWithContext('com.sun.star.frame.Desktop',remote)
src=Path(sys.argv[1]).resolve()
target=Path(sys.argv[2]).resolve()
doc=desktop.loadComponentFromURL(src.as_uri(),'_blank',0,(prop('Hidden',True),))
if not doc:raise RuntimeError('LibreOffice failed to open DOCX')
desc=doc.createSearchDescriptor();desc.SearchString='Replace this sentence.'
hit=doc.findFirst(desc)
if not hit:raise RuntimeError('visible source text not found')
hit.String='Edited inside LibreOffice.'
doc.storeAsURL(target.as_uri(),(prop('FilterName','Office Open XML Text'),prop('Overwrite',True)))
doc.close(True)
desktop.terminate()
""", encoding="utf-8")
office = subprocess.Popen([
    "soffice", "-env:UserInstallation=" + (root / "profile").as_uri(),
    "--headless", "--norestore", "--nodefault", "--nofirststartwizard",
    "--accept=socket,host=127.0.0.1,port=20125;urp;StarOffice.ServiceManager",
])
try:
    subprocess.run(["/usr/bin/python3", str(probe), str(root/"fixture.docx"), str(root/"edited.docx")], check=True, timeout=90)
finally:
    office.terminate()
    try: office.wait(timeout=5)
    except subprocess.TimeoutExpired: office.kill()
    shutil.rmtree(root/"profile", ignore_errors=True)
result = subprocess.run([str(binary), "unpack", str(root/"edited.docx"), "-o", str(root/"restored")], text=True, capture_output=True)
(root/"receipt.txt").write_text(result.stdout + result.stderr, encoding="utf-8")
print(result.stdout, result.stderr)
if result.returncode:
    # Preserve the actual saved DOCX for diagnosing any incompatibility.
    sys.exit(result.returncode)
got=(root/"restored"/"fixture.md").read_text(encoding="utf-8")
assert "Edited inside LibreOffice" in got and "Replace this sentence" not in got, got
assert "Keep **this** original block." in got, got
print("LibreOffice edit-and-save round trip passed.")
