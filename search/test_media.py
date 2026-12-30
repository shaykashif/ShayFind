"""Local fixtures only. Exercise available packs without requiring them in core."""

import io
import os
import shutil
import socket
import subprocess
import tempfile
import unittest
from contextlib import closing
from ctypes import c_ushort
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

import numpy as np
import pypdfium2 as pdfium
from defusedxml.common import DefusedXmlException
from PIL import Image, ImageDraw, ImageFont, TiffImagePlugin

if __package__:
    from . import media
else:
    import media


def _pdf_fixture(path, image):
    """One selectable text page followed by a page containing only pixels."""
    with pdfium.PdfDocument.new() as document:
        with closing(document.new_page(650, 250)) as page:
            sentence = "The first page has a searchable text layer with enough text."
            obj = pdfium.raw.FPDFPageObj_NewTextObj(document, b"Helvetica", 14)
            chars = (c_ushort * (len(sentence) + 1))(*map(ord, sentence), 0)
            if not obj or not pdfium.raw.FPDFText_SetText(obj, chars):
                raise ValueError("Unable to create test text")
            pdfium.raw.FPDFPageObj_Transform(obj, 1, 0, 0, 1, 30, 195)
            pdfium.raw.FPDFPage_InsertObject(page, obj)
            page.gen_content()
        with closing(document.new_page(*image.size)) as page:
            stamp = pdfium.PdfImage.new(document)
            with closing(pdfium.PdfBitmap.from_pil(image)) as bitmap:
                stamp.set_bitmap(bitmap)
                stamp.set_matrix(pdfium.PdfMatrix(a=image.width, d=image.height))
                page.insert_obj(stamp)
                page.gen_content()
                document.save(path)


def _speech_fixture():
    """Synthesize original test speech with the installed Windows voice."""
    ps = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    script = """
        $ErrorActionPreference = 'Stop'
        Add-Type -AssemblyName System.Speech
        $voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
        $stream = New-Object System.IO.MemoryStream
        $voice.SetOutputToWaveStream($stream)
        $voice.Speak('The summer conference begins on September twenty first. Please bring your passport and boarding pass.')
        $voice.Dispose()
        $buf = $stream.ToArray()
        [Console]::OpenStandardOutput().Write($buf, 0, $buf.Length)
    """
    return subprocess.run(
        [str(ps), "-NoProfile", "-NonInteractive", "-Command", script],
        capture_output=True,
        check=True,
        creationflags=subprocess.CREATE_NO_WINDOW,
    ).stdout


def _clip(path, colors, audio=None):
    import av

    with av.open(str(path), "w") as movie:
        video = movie.add_stream("libx264", rate=4)
        video.codec_context.width = 320
        video.codec_context.height = 240
        video.codec_context.pix_fmt = "yuv420p"
        if audio:
            sound = movie.add_stream("aac", rate=22050)
            sound.codec_context.layout = "mono"
        for color in colors:
            for _ in range(4):
                frame = av.VideoFrame.from_image(Image.new("RGB", (320, 240), color))
                movie.mux(video.encode(frame))
        movie.mux(video.encode())
        if audio:
            with av.open(io.BytesIO(audio)) as src:
                for frame in src.decode(audio=0):
                    movie.mux(sound.encode(frame))
            movie.mux(sound.encode())


class MediaChecks(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.enterContext(
            patch.object(socket.socket, "connect", side_effect=AssertionError("Network access"))
        )
        self.enterContext(patch.object(socket, "getaddrinfo", side_effect=AssertionError("DNS access")))

    def test_document_readers(self):
        files = [
            (
                "memo.docx",
                {"word/document.xml": "<body><p><r><t>Planning</t></r></p></body>"},
                "Planning",
                None,
            ),
            (
                "memo.odt",
                {"content.xml": "<body><h>Meeting</h><p>Annual <span>review</span></p></body>"},
                "Meeting\nAnnual review",
                None,
            ),
            ("deck.odp", {"content.xml": "<body><page><p>Tourism</p></page></body>"}, "Tourism", 1),
            ("costs.ods", {"content.xml": "<body><table><p>Revenue</p></table></body>"}, "Revenue", 1),
            (
                "show.pptx",
                {"ppt/slides/slide2.xml": "<sld><p><r><t>Solar</t></r></p></sld>"},
                "Solar",
                2,
            ),
            (
                "table.xlsx",
                {
                    "xl/sharedStrings.xml": "<sst><si><t>Rates</t></si></sst>",
                    "xl/worksheets/sheet3.xml": '<sheet><row><c t="s"><v>0</v></c><c><v>98</v></c></row></sheet>',
                },
                "Rates\t98",
                3,
            ),
        ]
        for filename, members, expected, page in files:
            path = self.folder / filename
            with ZipFile(path, "w") as package:
                for key, value in members.items():
                    package.writestr(key, value)
            (part,) = media.extract(path)
            self.assertEqual((part.text, part.page), (expected, page))

    def test_untrusted_inputs(self):
        path = self.folder / "malicious.docx"
        with ZipFile(path, "w") as package:
            package.writestr(
                "word/document.xml",
                '<!DOCTYPE a [<!ENTITY x SYSTEM "file:///C:/Windows/win.ini">]>'
                "<body><p><t>&x;</t></p></body>",
            )
        with self.assertRaises(DefusedXmlException):
            list(media.extract(path))
        if media.packs.has_pack("recordings"):
            import av

            playlist = self.folder / "remote.mp4"
            playlist.write_text(
                "#EXTM3U\n#EXT-X-TARGETDURATION:8\n#EXTINF:8,\nhttps://invalid.example/a.ts\n"
            )
            with self.assertRaises(av.error.FFmpegError):
                list(media.extract(playlist))
        denied = self.folder / "credentials.png"
        denied.write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "available file"):
            media.embed_example(denied)

    def test_pdf_text_and_bounded_raster_without_ocr(self):
        path = self.folder / "document.pdf"
        pixels = Image.new("RGB", (1800, 90), "white")
        ImageDraw.Draw(pixels).rectangle((40, 35, 90, 78), fill="black")
        _pdf_fixture(path, pixels)
        observed = []

        def no_ocr(image):
            observed.append((image.mode, image.size, image.getextrema()))
            return ""

        with patch.object(media, "_ocr", side_effect=no_ocr):
            (first,) = media.extract(path)
        self.assertIn("searchable", first.text)
        self.assertEqual(first.page, 1)
        self.assertEqual(observed, [("L", (3000, 150), (0, 255))])
        path.write_bytes(b"not a PDF")
        with self.assertRaisesRegex(ValueError, "header"):
            list(media.extract(path))
        path.write_bytes(b"%PDF-1.7\ntruncated")
        with self.assertRaisesRegex(ValueError, "Unreadable"):
            list(media.extract(path))

    def test_system_ocr_uses_only_pipes_and_is_optional(self):
        image = Image.new("RGB", (100, 80), "blue")
        with patch("shutil.which", return_value=None), patch("subprocess.run") as run:
            self.assertEqual(media._tesseract(image), "")
            run.assert_not_called()
        with patch("shutil.which", return_value="/usr/bin/tesseract"), patch("subprocess.run") as run:
            run.return_value.stdout = b"Receipt\n"
            self.assertEqual(media._tesseract(image), "Receipt")
            self.assertEqual(run.call_args.args[0], ["/usr/bin/tesseract", "stdin", "stdout"])
            self.assertTrue(run.call_args.kwargs["input"].startswith(b"\x89PNG"))
            self.assertNotIn("shell", run.call_args.kwargs)
            for failure in (OSError(), subprocess.TimeoutExpired("tesseract", 20),
                            subprocess.CalledProcessError(1, "tesseract")):
                run.side_effect = failure
                self.assertEqual(media._tesseract(image), "")

    @unittest.skipUnless(os.name == "nt", "Windows OCR and table layout")
    def test_scanned_text_and_pdf(self):
        image = Image.new("RGB", (650, 250), "white")
        font = ImageFont.truetype("arial.ttf", 38)
        ImageDraw.Draw(image).text(
            (10, 10),
            "Skyline                 Total\nGames                  35000",
            fill="black",
            font=font,
        )
        screenshot = self.folder / "sample.png"
        image.save(screenshot)
        (part,) = media.extract(screenshot)
        self.assertIn("Skyline\tTotal", part.text)
        if media.packs.has_pack("photos"):
            self.assertEqual((512,), part.visual.shape)
        else:
            self.assertIsNone(part.visual)
        pdf = self.folder / "scanned.pdf"
        _pdf_fixture(pdf, image)
        first, second = media.extract(pdf)
        self.assertIn("searchable", first.text)
        self.assertIn("Games", second.text)
        self.assertEqual(2, second.page)

    @unittest.skipUnless(os.name != "nt" and shutil.which("tesseract", path=media.TESSERACT_PATH),
                         "System Tesseract")
    def test_system_ocr_pdf(self):
        image = Image.new("RGB", (600, 180), "white")
        font = ImageFont.load_default(size=40)
        ImageDraw.Draw(image).text((35, 48), "Annual conference", font=font, fill="black")
        path = self.folder / "conference.pdf"
        _pdf_fixture(path, image)
        first, second = media.extract(path)
        self.assertIn("searchable", first.text)
        self.assertIn("conference", second.text.lower())
        self.assertEqual(second.page, 2)

    @unittest.skipUnless(media.packs.has_pack("photos"), "Photos pack")
    def test_photo_and_scene_vectors(self):
        photo = self.folder / "red.jpg"
        fields = Image.Exif()
        fields[272] = "Orion"
        Image.new("RGB", (320, 240), "red").save(photo, exif=fields)
        (still,) = media.extract(photo)
        self.assertIn("Orion", still.text)
        self.assertGreater(still.visual @ media.embed_example(photo), 0.99)
        red = media.embed_query("red color")
        blue = media.embed_query("blue color")
        self.assertGreater(red @ still.visual, blue @ still.visual)
        for vector in (still.visual, red, media.embed_query("sunrise " * 150)):
            self.assertEqual(vector.shape, (512,))
            self.assertAlmostEqual(float(np.linalg.norm(vector)), 1, places=5)
        if not media.packs.has_pack("recordings"):
            return
        movie = self.folder / "scenes.mp4"
        _clip(movie, ["red", "red", "blue", "blue"])
        before, after = media.extract(movie)
        self.assertEqual((before.start, after.start), (0, 2))
        self.assertGreater(blue @ after.visual, blue @ before.visual)
        self.assertGreater(media.embed_example(movie) @ before.visual, 0.5)

    @unittest.skipUnless(media.packs.has_pack("recordings"), "Recordings pack")
    def test_long_still_keeps_its_first_timestamp(self):
        path = self.folder / "slides.mp4"
        _clip(path, ["red"] * 12 + ["blue"] * 12 + ["red"] * 6)
        self.assertEqual([start for start, _ in media._frames(path)], [0, 12, 24])

    @unittest.skipUnless(media.packs.has_pack("photos"), "Photos pack")
    def test_raw_photo_without_embedded_preview(self):
        # Generate a Bayer DNG with an identity color matrix. No external
        # camera images are required to exercise the rawpy demosaic fallback.
        path = self.folder / "capture.dng"
        tags = TiffImagePlugin.ImageFileDirectory_v2()
        rational = TiffImagePlugin.IFDRational
        tags[50706], tags[50707] = bytes((1, 4, 0, 0)), bytes((1, 1, 0, 0))
        tags[271], tags[272], tags[50708] = "Orion", "Orion 55", "Orion 55"
        tags[262], tags[33421], tags[33422] = 32803, (2, 2), bytes((0, 1, 1, 2))
        tags[50714], tags[50717], tags[50778] = 0, 65535, 21
        tags[50721] = tuple(rational(int(i % 4 == 0), 1) for i in range(9))
        tags.tagtype[50721] = 10
        tags[50728] = tuple(rational(1, 1) for _ in range(3))
        data = np.tile(np.linspace(1000, 60000, 256, dtype=np.uint16), (256, 1))
        Image.fromarray(data).save(path, format="TIFF", tiffinfo=tags)
        (part,) = media.extract(path)
        self.assertIn("Orion 55", part.text)
        self.assertEqual((512,), part.visual.shape)

    @unittest.skipUnless(os.name == "nt", "Windows synthetic voice fixture")
    @unittest.skipUnless(media.packs.has_pack("recordings"), "Recordings pack")
    def test_words_and_scenes(self):
        wav = self.folder / "itinerary.wav"
        wav.write_bytes(_speech_fixture())
        speech = list(media.extract(wav))
        transcript = " ".join(part.text for part in speech)
        self.assertIn("Speaker 1", transcript)
        self.assertIn("passport", transcript.lower())
        self.assertTrue(all(word["end"] >= word["start"] for part in speech for word in part.words))
        movie = self.folder / "travel.mp4"
        _clip(movie, ["blue"] * 4 + ["red"] * 4, wav.read_bytes())
        pieces = list(media.extract(movie))
        self.assertTrue(any(part.words for part in pieces))
        self.assertTrue(any(part.preview and part.text for part in pieces))
        if media.packs.has_pack("photos"):
            self.assertTrue(any(part.visual is not None and part.text for part in pieces))
        else:
            self.assertTrue(all(part.visual is None for part in pieces))

    @unittest.skipUnless(media.packs.has_pack("photos") and media.packs.has_pack("recordings"),
                         "Photos and Recordings packs")
    def test_search_and_forget_scenes(self):
        # Use the same absolute imports as the worker when run with unittest
        # module discovery from the project root.
        if __package__:
            import sys

            self.enterContext(patch.object(sys, "path", [str(Path(__file__).parent), *sys.path]))
        import catalog
        import engine
        import ingest
        import semantic

        root = self.folder / "library"
        root.mkdir()
        _clip(root / "a.mp4", ["red"] * 6 + ["blue"] * 2)
        for i, color in enumerate(["blue", "red", "white"]):
            Image.new("RGB", (320, 240), color).save(root / f"pic{i}.jpg")
        example = self.folder / "example.jpg"
        Image.new("RGB", (480, 360), "blue").save(example)
        db = catalog.connect(self.folder / "index", initialize=True)
        self.addCleanup(db.close)
        catalog.add(db, root)
        ((fid, full),) = catalog.roots(db).items()
        ingest.register(db, fid, ingest.walk(full))
        indexer = ingest.Indexer(db)
        for row in db.execute("SELECT * FROM files").fetchall():
            indexer.index(row)
        semantic.persist_graphs(db)
        search = engine.Search(db)
        self.assertEqual(search.search("video blue color")[0]["start"], 6)
        self.assertEqual(Path(search.search("photo red color")[0]["path"]).name, "pic1.jpg")
        # Both the blue photo and blue scene are valid matches.
        matches = {Path(r["path"]).name: r["start"] for r in search.example(example)[:2]}
        self.assertEqual(matches, {"pic0.jpg": None, "a.mp4": 6})
        import base64

        from server import previews

        for hit in previews(db, search.example(example)[:2]):
            self.assertTrue(base64.b64decode(hit["thumbnail"]).startswith(b"\xff\xd8"))
        catalog.remove(db, full)
        self.assertFalse(search.search("video blue color"))
        self.assertFalse(search.example(example))
        for table in ("parts", "vectors", "graphs", "previews"):
            self.assertEqual(db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0], 0)


if __name__ == "__main__":
    unittest.main()
