#!/usr/bin/env python3
"""Generates deterministic cross-engine golden document fixtures in tests/fixtures/documents/.

Both the Rust engine (`cleardiff-core` cargo test) and the HarmonyOS/Web JS engine
(`ui/tests/document.test.mjs`) run against these exact files to enforce output parity.
"""

import json
import os
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT_DIR = os.path.join(ROOT, "tests", "fixtures", "documents")


def main() -> None:
    os.makedirs(OUT_DIR, exist_ok=True)

    # 1. sample_contract.docx (body + table + w:del/w:ins + mc:Fallback + header + footer + comments)
    docx_path = os.path.join(OUT_DIR, "sample_contract.docx")
    with zipfile.ZipFile(docx_path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr(
            "word/document.xml",
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
            ' xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">\n'
            "  <w:body>\n"
            "    <w:p><w:r><w:t>Master Service Agreement &amp; SLA</w:t></w:r></w:p>\n"
            "    <w:p><w:r><w:t>Delivery: </w:t></w:r>"
            "<w:del><w:r><w:delText>30 days</w:delText></w:r></w:del>"
            "<w:ins><w:r><w:t>15 days</w:t></w:r></w:ins></w:p>\n"
            "    <mc:AlternateContent>\n"
            '      <mc:Choice Requires="wps"><w:p><w:r><w:t>Clause 2.1 Accepted</w:t></w:r></w:p></mc:Choice>\n'
            "      <mc:Fallback><w:p><w:r><w:t>Clause 2.1 Accepted</w:t></w:r></w:p></mc:Fallback>\n"
            "    </mc:AlternateContent>\n"
            "    <w:tbl>\n"
            "      <w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc>"
            "<w:tc><w:p><w:r><w:t>Amount</w:t></w:r></w:p></w:tc></w:tr>\n"
            "      <w:tr><w:tc><w:p><w:r><w:t>License</w:t></w:r></w:p></w:tc>"
            "<w:tc><w:p><w:r><w:t>79 CNY</w:t></w:r></w:p></w:tc></w:tr>\n"
            "    </w:tbl>\n"
            "  </w:body>\n"
            "</w:document>",
        )
        z.writestr(
            "word/header1.xml",
            '<?xml version="1.0"?>'
            '<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
            "<w:p><w:r><w:t>CONFIDENTIAL DRAFT</w:t></w:r></w:p></w:hdr>",
        )
        z.writestr(
            "word/footer1.xml",
            '<?xml version="1.0"?>'
            '<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
            "<w:p><w:r><w:t>Page 1 of 1</w:t></w:r></w:p></w:ftr>",
        )
        z.writestr(
            "word/comments.xml",
            '<?xml version="1.0"?>'
            '<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
            '<w:comment w:id="1" w:author="Legal">'
            "<w:p><w:r><w:t>Verify delivery SLA before signing.</w:t></w:r></w:p>"
            "</w:comment></w:comments>",
        )

    # 2. sample_slides.pptx (2 slides + speaker notes on slide 1)
    pptx_path = os.path.join(OUT_DIR, "sample_slides.pptx")
    with zipfile.ZipFile(pptx_path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr(
            "ppt/slides/slide1.xml",
            '<p:sld xmlns:p="urn:p" xmlns:a="urn:a"><a:p><a:r><a:t>ClearDiff v1.3 Roadmap</a:t></a:r></a:p></p:sld>',
        )
        z.writestr(
            "ppt/notesSlides/notesSlide1.xml",
            '<p:notes xmlns:p="urn:p" xmlns:a="urn:a"><a:p><a:r><a:t>Mention offline Ed25519 certs.</a:t></a:r></a:p></p:notes>',
        )
        z.writestr(
            "ppt/slides/slide2.xml",
            '<p:sld xmlns:p="urn:p" xmlns:a="urn:a"><a:p><a:r><a:t>Cross-Engine Parity Verified</a:t></a:r></a:p></p:sld>',
        )

    # 3. sample_doc.odt (CDATA + tracked deletion + heading)
    odt_path = os.path.join(OUT_DIR, "sample_doc.odt")
    with zipfile.ZipFile(odt_path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr(
            "content.xml",
            "<office:body><text:h>Architecture Spec</text:h>"
            "<text:p>Check <![CDATA[a < b & c]]></text:p>"
            "<text:p><text:deletion>Obsolete</text:deletion>Active Line</text:p></office:body>",
        )

    # 4. sample_cn.rtf (Chinese unicode escape + field fldrslt)
    rtf_path = os.path.join(OUT_DIR, "sample_cn.rtf")
    with open(rtf_path, "wb") as f:
        f.write(
            rb'{\rtf1\ansi\ansicpg936\uc2\u26126\'c3\'f7\u38236\'be\'b5 \par '
            rb'{\field{\*\fldinst HYPERLINK "https://fwpt.cn"}{\fldrslt ClearDiff Portal}}}'
        )

    # 5. sample_text.pdf (valid PDF 1.4 with proper xref so BOTH Rust pdf-extract & JS parser extract it)
    stream_content = (
        b"BT\n/F1 12 Tf\n72 720 Td\n(ClearDiff Golden Fixture) Tj\n"
        b"0 -20 Td\n(Line Two Parity Check) Tj\nET\n"
    )
    objs = [
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
        f"5 0 obj\n<< /Length {len(stream_content)} >>\nstream\n".encode("ascii")
        + stream_content
        + b"endstream\nendobj\n",
    ]
    pdf_bytes = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for obj in objs:
        offsets.append(len(pdf_bytes))
        pdf_bytes.extend(obj)
    xref_pos = len(pdf_bytes)
    pdf_bytes.extend(f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode("ascii"))
    for off in offsets[1:]:
        pdf_bytes.extend(f"{off:010d} 00000 n \n".encode("ascii"))
    pdf_bytes.extend(
        f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode("ascii")
    )
    with open(os.path.join(OUT_DIR, "sample_text.pdf"), "wb") as f:
        f.write(pdf_bytes)

    expected = {
        "sample_contract.docx": {
            "mustContain": [
                "Master Service Agreement & SLA",
                "Delivery: 15 days",
                "Clause 2.1 Accepted",
                "Item\tAmount",
                "License\t79 CNY",
                "--- Headers ---",
                "CONFIDENTIAL DRAFT",
                "--- Footers ---",
                "Page 1 of 1",
                "--- Comments ---",
                "Verify delivery SLA before signing.",
            ],
            "mustNotContain": ["30 days"],
            "exactNormalized": (
                "Master Service Agreement & SLA\n"
                "Delivery: 15 days\n"
                "Clause 2.1 Accepted\n"
                "Item\tAmount\n"
                "License\t79 CNY\n\n"
                "--- Headers ---\n"
                "CONFIDENTIAL DRAFT\n\n"
                "--- Footers ---\n"
                "Page 1 of 1\n\n"
                "--- Comments ---\n"
                "Verify delivery SLA before signing."
            ),
        },
        "sample_slides.pptx": {
            "mustContain": [
                "ClearDiff v1.3 Roadmap",
                "[Notes] Mention offline Ed25519 certs.",
                "Cross-Engine Parity Verified",
            ],
            "exactNormalized": (
                "ClearDiff v1.3 Roadmap\n"
                "[Notes] Mention offline Ed25519 certs.\n"
                "Cross-Engine Parity Verified"
            ),
        },
        "sample_doc.odt": {
            "mustContain": ["Architecture Spec", "Check a < b & c", "Active Line"],
            "mustNotContain": ["Obsolete"],
            "exactNormalized": "Architecture Spec\nCheck a < b & c\nActive Line",
        },
        "sample_cn.rtf": {
            "mustContain": ["明镜", "ClearDiff Portal"],
            "mustNotContain": ["HYPERLINK"],
            "exactNormalized": "明镜\nClearDiff Portal",
        },
        "sample_text.pdf": {
            "mustContain": ["ClearDiff Golden Fixture", "Line Two Parity Check"],
        },
    }
    with open(os.path.join(OUT_DIR, "expected.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(expected, f, ensure_ascii=False, indent=2)
        f.write("\n")

    print(f"Generated {len(expected)} cross-engine document fixtures in {OUT_DIR}")


if __name__ == "__main__":
    main()
