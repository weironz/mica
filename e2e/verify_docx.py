"""Check the Word package downloaded through the real mobile page menu."""
import posixpath
import sys
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import ZipFile

NS = {
    "w": "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
    "wp": "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
    "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
}


def attribute(node, ns, key):
    return node.attrib[f"{{{NS[ns]}}}{key}"]


with ZipFile(sys.argv[1]) as package:
    assert package.testzip() is None
    doc = ET.fromstring(package.read("word/document.xml"))
    body = "".join(node.text or "" for node in doc.findall(".//w:t", NS))
    assert "Mica 系统架构总览" in body and "离线交付验收" in body
    assert doc.findall(".//w:tbl/w:tr/w:tc", NS), "expected an editable Word table"
    assert doc.findall(".//w:pPr/w:pStyle", NS), "expected styled headings"
    rels = {rel.attrib["Id"]: rel for rel in ET.fromstring(package.read("word/_rels/document.xml.rels"))}
    media = set()
    for blip in doc.findall(".//a:blip", NS):
        rel = rels[attribute(blip, "r", "embed")]
        assert rel.get("TargetMode") != "External", "linked image would need network access"
        target = posixpath.normpath(posixpath.join("word", rel.attrib["Target"]))
        assert len(package.read(target)) > 0
        media.add(target)
    assert len(media) >= 5, f"expected screenshot, Mermaid, board and two formulas, found {media}"
    screenshot = (Path(__file__).resolve().parents[1] / "docs/assets/large-workspace-optimized.png").read_bytes()
    assert any(package.read(path) == screenshot for path in media), "private screenshot bytes missing from DOCX"
    section = doc.find(".//w:sectPr", NS)
    page = section.find("w:pgSz", NS)
    margins = section.find("w:pgMar", NS)
    width_twips = int(attribute(page, "w", "w")) - sum(int(attribute(margins, "w", k)) for k in ("left", "right"))
    for extent in doc.findall(".//wp:extent", NS):
        assert 0 < int(extent.attrib["cx"]) <= width_twips * 635 + 635, "graphic exceeds text width"
    print(f"Mobile Word download: native tables, embedded media ({len(media)}) and page width verified.")
