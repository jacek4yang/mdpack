#!/bin/bash
# render.sh file.docx outprefix [dpi]
set -e
d=$(mktemp -d); timeout 120 soffice -env:UserInstallation=file:///tmp/lolead --headless --convert-to pdf --outdir $d "$1" >/dev/null 2>&1
b=$(basename "${1%.docx}"); mv $d/$b.pdf $2.pdf; rm -f $2-*.png; pdftoppm -r ${3:-70} -png $2.pdf $2; ls $2-*.png | wc -l
