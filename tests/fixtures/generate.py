"""Generates the small PDFs in tests/fixtures/redact and tests/fixtures/fonts.

    python3 tests/fixtures/generate.py        (needs fontTools)

Everything that must be gone after redacting the box (140, 610)-(360, 660) on page 1 contains the
word SECRET. The fonts are made up here, so no licensed font is stored in the repository.
"""
import io, os
HERE = os.path.dirname(os.path.abspath(__file__))
D = os.path.join(HERE, "redact")
def st(d,b): 
    if isinstance(b,str): b=b.encode('latin1')
    return (f"<< {d} /Length {len(b)} >>\nstream\n").encode('latin1')+b+b"\nendstream"
def w(name,objs,root=1):
    o=b"%PDF-1.7\n"; off={}
    for n in sorted(objs):
        off[n]=len(o); b=objs[n]; b=b if isinstance(b,bytes) else b.encode('latin1')
        o+=b"%d 0 obj\n"%n+b+b"\nendobj\n"
    x=len(o); m=max(objs)+1
    o+=b"xref\n0 %d\n0000000000 65535 f \n"%m
    for n in range(1,m): o+= b"%010d 00000 n \n"%off[n] if n in off else b"0000000000 65535 f \n"
    o+=b"trailer << /Size %d /Root %d 0 R >>\nstartxref\n%d\n%%%%EOF\n"%(m,root,x)
    open(f"{D}/{name}.pdf","wb").write(o)
FONT="<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
def base(extra_cat="",annots="",page="",content="BT /F1 12 Tf 50 750 Td (hello) Tj ET",res="/Font << /F1 5 0 R >>"):
    return {1:f"<< /Type /Catalog /Pages 2 0 R {extra_cat} >>",2:"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
     3:f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << {res} >> /Annots [{annots}] {page} >>",
     4:st("",content),5:FONT}
AF="/AcroForm << /Fields [%s] /DA (/Helv 12 Tf 0 g) /DR << /Font << /Helv 5 0 R >> >> %s >>"
R="/Rect [150 620 350 650]"
W=f"/Type /Annot /Subtype /Widget /P 3 0 R {R} /F 4 /DA (/Helv 12 Tf 0 g) /AP << /N 20 0 R >>"
def ap(s): return st("/Type /XObject /Subtype /Form /BBox [0 0 200 30] /Resources << /Font << /Helv 5 0 R >> >>",f"/Tx BMC BT /Helv 12 Tf 2 10 Td ({s}) Tj ET EMC")
def form(name,d,aps="APSECRET",kid=None,extra={},af=""):
    fld="10 0 R"; an="11 0 R" if kid else "10 0 R"
    o=base(AF%(fld,af),an); o[10]=d; o[20]=ap(aps)
    if kid: o[11]=kid
    o.update(extra); w(name,o)
SIG="<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /Name (SIGNERSECRET) /Contents <00> /ByteRange [0 0 0 0] >>"
form("sig",f"<< {W} /FT /Sig /T (s) /V 12 0 R >>",extra={12:SIG})
form("sigkid","<< /FT /Sig /T (s) /V 12 0 R /Kids [11 0 R] >>",kid=f"<< {W} /Parent 10 0 R >>",extra={12:SIG})
OPT="/Opt [(ALPHA) (BRAVOSECRET) (CHARLIE)]"
form("list",f"<< {W} /FT /Ch /T (l) {OPT} /V (BRAVOSECRET) /I [1] >>")
form("combo",f"<< {W} /FT /Ch /Ff 131072 /T (l) {OPT} /V (BRAVOSECRET) /I [1] >>")
form("comboedit",f"<< {W} /FT /Ch /Ff 393216 /T (l) {OPT} /V (BRAVOSECRET) /I [1] >>")
form("combokid",f"<< /Kids [11 0 R] /FT /Ch /Ff 131072 /T (l) {OPT} /V (BRAVOSECRET) /I [1] >>",kid=f"<< {W} /Parent 10 0 R >>")
form("check",f"<< {W.replace('/N 20 0 R','/N << /SECRETyes 20 0 R /Off 21 0 R >>')} /FT /Btn /T (hivpositive) /V /SECRETyes /AS /SECRETyes >>",aps="TICK",extra={21:ap("")})
form("textdv","<< /FT /Tx /T (t) /V (VSECRET) /DV (DVSECRET) /TU (TUSECRET) /RV (RVSECRET) /Kids [11 0 R] >>",kid=f"<< {W} /Parent 10 0 R >>")
form("textplain",f"<< {W} /FT /Tx /T (t) /V (VSECRET) >>")
form("textlocked",f"<< {W.replace('/F 4','/F 68')} /FT /Tx /T (t) /V (VSECRET) >>")
form("texthidden",f"<< {W.replace('/F 4','/F 6')} /FT /Tx /T (t) /V (VSECRET) >>")
form("textapv",f"<< {W} /FT /Tx /T (t) >>")
form("push",f"<< {W} /FT /Btn /Ff 65536 /T (t) /MK << /CA (CAPSECRET) >> >>")
form("xfa",f"<< {W} /FT /Tx /T (t) /V (VSECRET) >>",extra={12:st("","<xfa:datasets><t>VSECRET XFASECRET</t></xfa:datasets>")},af="/XFA [(datasets) 12 0 R]")
# free text with popup outside
o=base("", "10 0 R 11 0 R"); o[10]=f"<< /Type /Annot /Subtype /FreeText {R} /Contents (CONTSECRET) /T (AUTHOR) /DA (/Helv 12 Tf) /AP << /N 20 0 R >> /Popup 11 0 R /P 3 0 R >>"
o[11]="<< /Type /Annot /Subtype /Popup /Rect [450 100 550 200] /Parent 10 0 R >>"; o[20]=ap("APSECRET"); w("freetext",o)
# tagged
o=base("/MarkInfo << /Marked true >> /StructTreeRoot 30 0 R","10 0 R",page="/StructParents 0",content="/P << /MCID 0 >> BDC BT /F1 12 Tf 160 630 Td (BODYSECRET) Tj ET EMC BT /F1 12 Tf 50 750 Td (hello) Tj ET")
o[10]=f"<< /Type /Annot /Subtype /Stamp {R} /Contents (CONTSECRET) /AP << /N 20 0 R >> /P 3 0 R /StructParent 1 >>";o[20]=ap("APSECRET")
o[30]="<< /Type /StructTreeRoot /K [31 0 R 32 0 R] >>"; o[31]="<< /Type /StructElem /S /P /P 30 0 R /Pg 3 0 R /K 0 /ActualText (ACTUALSECRET) >>"
o[32]="<< /Type /StructElem /S /Annot /P 30 0 R /Pg 3 0 R /K << /Type /OBJR /Obj 10 0 R >> /Alt (ALTSECRET) >>"; w("tagged",o)
# thumb / pieceinfo
def img(b,wd=8,h=8): return st(f"/Type /XObject /Subtype /Image /Width {wd} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8",b)
def pix(tag): return (tag.encode()*200)[:192]
o=base(page="/Thumb 12 0 R /PieceInfo << /App << /LastModified (D:2020) /Private 13 0 R >> >>",content="BT /F1 12 Tf 160 630 Td (BODYSECRET) Tj ET")
o[12]=img(pix("THUMBSECRET"));o[13]=st("","PIECESECRET");w("thumb",o)
# shared resources
def two(name,c1,c2,shared=True,x="/Im1 12 0 R"):
    res="6 0 R"
    o={1:"<< /Type /Catalog /Pages 2 0 R >>",2:"<< /Type /Pages /Kids [3 0 R 7 0 R] /Count 2 %s >>"%("/Resources 6 0 R" if shared=="inherit" else ""),
    3:"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R %s >>"%("" if shared=="inherit" else "/Resources 6 0 R"),
    7:"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 8 0 R %s >>"%("" if shared=="inherit" else "/Resources 6 0 R"),
    4:st("",c1),8:st("",c2),5:FONT,6:f"<< /Font << /F1 5 0 R >> /XObject << {x} >> >>",12:img(pix("IMGSECRET")),
    14:st("/Type /XObject /Subtype /Form /BBox [0 0 200 30] /Resources << /Font << /F1 5 0 R >> >>","BT /F1 12 Tf 2 10 Td (FORMSECRET) Tj ET")}
    w(name,o)
H="BT /F1 12 Tf 50 750 Td (hello) Tj ET"
I="q 200 0 0 30 150 620 cm /Im1 Do Q "; F="q 1 0 0 1 150 620 cm /Fm1 Do Q "
two("img_own_sharedres",I+H,H); two("img_inherit",I+H,H,"inherit"); two("img_twopages",I+H,I+H)
two("form_sharedres",F+H,H,x="/Fm1 14 0 R")
two("form_twopages",F+H,F+H,x="/Fm1 14 0 R")
o=base(content=F+H,res="/Font << /F1 5 0 R >> /XObject << /Fm1 14 0 R >>"); o[14]=st("/Type /XObject /Subtype /Form /BBox [0 0 200 30] /Resources << /Font << /F1 5 0 R >> >>","BT /F1 12 Tf 2 10 Td (FORMSECRET) Tj ET"); w("form_single",o)
o=base(content="/Span << /ActualText (INLINEACT_SECRET) >> BDC BT /F1 12 Tf 160 630 Td (BODYSECRET) Tj ET EMC /Span /MC0 BDC BT /F1 12 Tf 200 630 Td (XSECRET) Tj ET EMC /Span << /ActualText (HALFSECRET) >> BDC BT /F1 12 Tf 160 640 Td (YSECRET) Tj 0 -200 Td (zz) Tj ET EMC BT /F1 12 Tf 50 750 Td (hello) Tj ET",res="/Font << /F1 5 0 R >> /Properties << /MC0 13 0 R >>")
o[13]="<< /ActualText (PROPSECRET) >>";w("marks",o)

# a list of images per page that names one only the first page draws
o=base(); o[2]="<< /Type /Pages /Kids [3 0 R 7 0 R 9 0 R] /Count 3 >>"; o[4]=st("",I+H); o[12]=img(pix("IMGSECRET")); o[13]="<< /Im1 12 0 R >>"
o[3]=o[3].replace("/Font <<","/XObject 13 0 R /Font <<"); o[8]=st("",H)
o[7]="<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 8 0 R /Resources << /XObject 13 0 R /Font << /F1 5 0 R >> >> >>"
o[9]="<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject 13 0 R >> >>"; w("img_emptypage",o)
form("radio","<< /FT /Btn /Ff 49152 /T (choice) /V /SECRETchoice /Kids [11 0 R] >>",aps="TICK",kid=f"<< {W.replace('/N 20 0 R','/N << /SECRETchoice 20 0 R >>')} /Parent 10 0 R /AS /SECRETchoice >>")

# --- fonts: a subset with made-up shapes ---
D = os.path.join(HERE, "fonts")
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
def make_font(chars, notdef_box):
    names=[".notdef"]+["g%04X"%ord(c) for c in chars]
    fb=FontBuilder(1000,isTTF=True); fb.setupGlyphOrder(names); fb.setupCharacterMap({ord(c):"g%04X"%ord(c) for c in chars})
    glyphs={}; metrics={}
    for i,n in enumerate(names):
        pen=TTGlyphPen(None); ch=None if i==0 else chars[i-1]
        if (i==0 and notdef_box) or (ch and ch!=" "):
            top=700 if i==0 else 300+ord(ch)%97*4
            for p in [[(50,0),(50,top),(450,top),(450,0)]]+([] if i==0 else [[(100+ord(ch)%7*20,50),(300,50),(300,200),(100+ord(ch)%7*20,200)]]):
                pen.moveTo(p[0]); [pen.lineTo(q) for q in p[1:]]; pen.closePath()
        glyphs[n]=pen.glyph(); metrics[n]=(500,50)
    fb.setupGlyf(glyphs); fb.setupHorizontalMetrics(metrics); fb.setupHorizontalHeader(ascent=800,descent=-200)
    fb.setupNameTable({"familyName":"Fixture","styleName":"Regular"}); fb.setupOS2(); fb.setupPost(); fb.font["head"].created=fb.font["head"].modified=0
    b=io.BytesIO(); fb.font.recalcTimestamp=False; fb.save(b); return b.getvalue(),names
DESC="<< /Type /FontDescriptor /FontName /ABCDEF+Fixture /Flags %d /FontBBox [0 -200 500 800] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>"
def simple(name,chars,tj,box=False):
    b,_=make_font(chars,box); ws=" ".join("500" if chr(c) in chars else "0" for c in range(32,256))
    o=base(content=f"BT /F1 40 Tf 50 600 Td {tj} ET")
    o[5]=f"<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Fixture /Encoding /WinAnsiEncoding /FirstChar 32 /LastChar 255 /Widths [{ws}] /FontDescriptor 6 0 R >>"
    o[6]=DESC%32; o[7]=st(f"/Length1 {len(b)}",b.decode("latin1")); w(name,o)
simple("subset","Helo ","(Hello) Tj"); simple("subset_box","Helo ","(Hello) Tj",True)
simple("nospace","Helowrd","[(Hello) -300 (world)] TJ")
# one glyph for "fi", none for f or i
b,names=make_font("oce\ufb01",True); g=lambda c:names.index("g%04X"%ord(c)); codes=[(g("o"),"o"),(g("\ufb01"),"fi"),(g("c"),"c"),(g("e"),"e")]
o=base(content="BT /F1 40 Tf 50 600 Td <"+"".join("%04X"%k for k,_ in codes)+"> Tj ET")
o[5]="<< /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+Fixture /Encoding /Identity-H /DescendantFonts [8 0 R] /ToUnicode 9 0 R >>"
o[8]="<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+Fixture /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 6 0 R /CIDToGIDMap /Identity /DW 500 >>"
o[6]=DESC%4; o[7]=st(f"/Length1 {len(b)}",b.decode("latin1"))
o[9]=st("","/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange 4 beginbfchar\n"+"\n".join("<%04X> <%s>"%(k,"".join("%04X"%ord(x) for x in t)) for k,t in codes)+"\nendbfchar endcmap end end"); w("ligature",o)
