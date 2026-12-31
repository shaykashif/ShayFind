"""Read-only, offline document and media extraction for the index worker.

All image data, speaker clusters, decoded audio and transcriptions are kept in
memory. Only the caller stores passages. The vision, OCR and speech runtimes
load on first use, so a filename search doesn't start them.
"""

from __future__ import annotations

import io
import math
import os
import re
import shutil
import subprocess
from contextlib import closing, contextmanager
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path
from zipfile import ZipFile

import numpy as np

if __package__:
    from . import packs
    from .privacy import allow
else:
    import packs
    from privacy import allow


RAW = set(".arw .cr2 .cr3 .dng .nef .nrw .orf .pef .raf .raw .rw2 .srw .3fr .rwl .sr2".split())
HEIF = {".heic", ".heif"}
IMAGES = RAW | set(".png .jpg .jpe .jpeg .jfif .gif .bmp .tiff .tif .webp .heic .heif .avif".split())
VIDEOS = set(".mp4 .mov .m4v .mkv .avi .webm .mpg .mpeg .wmv .mts .m2ts .flv .3gp".split())
AUDIO = set(".wav .flac .mp3 .m4a .aac .opus .ogg .oga .aif .aiff .wma .m4b".split())
DOCS = {".pdf", ".docx", ".pptx", ".xlsx", ".odt", ".odp", ".ods"}
TESSERACT_PATH = "/usr/bin:/usr/local/bin:/opt/homebrew/bin:/opt/local/bin:/snap/bin"


@dataclass(slots=True)
class MediaPart:
    text: str
    start: float | None = None
    end: float | None = None
    visual: np.ndarray | None = None
    page: int | None = None
    words: list[dict] | None = None
    preview: bytes | None = None


def _local(path: Path) -> Path:
    """A second guard at the decoder boundary, also used for drop-by-example."""
    path = Path(path).absolute()
    if not allow(path) or not path.is_file():
        raise ValueError("Select a local, available file")
    return path


@lru_cache(maxsize=3)
def _session(name):
    import onnxruntime as ort

    ort.disable_telemetry_events()
    options = ort.SessionOptions()
    options.intra_op_num_threads = 3
    options.add_session_config_entry("session.intra_op.allow_spinning", "0")
    folder, file = name.split("/", 1)
    return ort.InferenceSession(str(packs.model_dir(folder) / file), options, providers=["CPUExecutionProvider"])


def _unit(vector):
    length = np.linalg.norm(vector)
    if not length > 0 or not np.isfinite(length):
        raise ValueError("Invalid embedding")
    return np.asarray(vector / length, dtype=np.float32)


def release_models():
    """Drop idle CLIP sessions. Concurrent users keep their own references."""
    _session.cache_clear()
    _tokenizer.cache_clear()


@lru_cache(maxsize=1)
def _tokenizer():
    from tokenizers import Tokenizer

    tokenizer = Tokenizer.from_file(str(packs.model_dir("clip-vit") / "tokenizer.json"))
    tokenizer.enable_truncation(max_length=77)
    return tokenizer


def embed_query(text: str) -> np.ndarray:
    """CLIP ViT-B/32 supports variable lengths up to 77 tokens including BOS and EOS."""
    ids = np.asarray([_tokenizer().encode(text).ids], dtype=np.int64)
    model = _session("clip-vit/text_model_quantized.onnx")
    return _unit(model.run(["text_embeds"], {"input_ids": ids})[0][0])


def _image_vector(image):
    from PIL import Image, ImageOps

    # The pinned CLIP processor specifies a bicubic center crop and RGB
    # channel normalization. Fit avoids an enormous intermediate panorama.
    crop = ImageOps.fit(image.convert("RGB"), (224, 224), Image.Resampling.BICUBIC)
    pixels = np.asarray(crop, dtype=np.float32) / 255
    pixels -= (0.48145466, 0.4578275, 0.40821073)
    pixels /= (0.26862954, 0.26130258, 0.27577711)
    model = _session("clip-vit/vision_model_quantized.onnx")
    return _unit(model.run(["image_embeds"], {"pixel_values": pixels.transpose(2, 0, 1)[None]})[0][0])


def _preview(image):
    """Keep the original aspect ratio. Exclude EXIF, coordinates and other metadata."""
    from PIL import Image

    small = image.convert("RGB")
    small.thumbnail((120, 120), Image.Resampling.LANCZOS)
    small.info.clear()
    data = io.BytesIO()
    small.save(data, format="JPEG", quality=75)
    return data.getvalue()


def _photo(path):
    from PIL import Image, ImageOps

    if path.suffix.lower() in RAW:
        import rawpy

        with rawpy.imread(str(path)) as raw:
            try:
                thumb = raw.extract_thumb()
            except (rawpy.LibRawNoThumbnailError, rawpy.LibRawUnsupportedThumbnailError):
                return Image.fromarray(raw.postprocess(half_size=True, use_camera_wb=True))
            if thumb.format == rawpy.ThumbFormat.BITMAP:
                return Image.fromarray(thumb.data)
            with Image.open(io.BytesIO(thumb.data), formats=["JPEG"]) as image:
                return ImageOps.exif_transpose(image).convert("RGB")
    if path.suffix.lower() in HEIF:
        from pi_heif import register_heif_opener

        register_heif_opener()
    # Limit decoders to actual raster formats. Never delegate a disguised
    # document to an external application.
    formats = ["JPEG", "PNG", "WEBP", "BMP", "TIFF", "GIF", "AVIF", "HEIF"]
    with Image.open(path, formats=formats) as image:
        image.draft("RGB", (3000, 3000))
        if image.width * image.height > 90_000_000:
            raise ValueError("Image exceeds the pixel budget")
        image.thumbnail((3500, 3500))
        return ImageOps.exif_transpose(image).convert("RGB")


def _metadata(path):
    import exifread

    try:
        with path.open("rb") as f:
            fields = exifread.process_file(f, details=False, extract_thumbnail=False)
        keys = (
            "Image Make",
            "Image Model",
            "EXIF LensModel",
            "EXIF DateTimeOriginal",
            "EXIF FocalLength",
            "EXIF FNumber",
            "EXIF ISOSpeedRatings",
            "EXIF ExposureTime",
        )
        return "  ".join(f"{k.split()[1]} {str(fields[k])[:120]}" for k in keys if k in fields)
    except Exception:
        # An invalid EXIF directory needn't discard a readable image.
        return ""


def _layout(lines):
    """Rejoin lines split by the OCR engine across table columns."""
    words = [(w.bounding_rect, w.text) for line in lines for w in line.words]
    words.sort(key=lambda w: w[0].y + w[0].height / 2)
    rows = []
    for rect, text in words:
        center = rect.y + rect.height / 2
        if not rows or center - rows[-1][0] > max(3, rect.height * 0.55):
            rows.append((center, []))
        rows[-1][1].append((rect, text))
    result = []
    for _, row in rows:
        line = []
        right = None
        for rect, text in sorted(row, key=lambda w: w[0].x):
            if right is not None:
                line.append("\t" if rect.x - right > rect.height * 1.5 else " ")
            line.append(text)
            right = rect.x + rect.width
        result.append("".join(line))
    return "\n".join(result)


def _ocr_pixels(image, edge):
    gray = image.convert("L")
    gray.thumbnail((edge, edge))
    if max(gray.size) < 1000:
        gray = gray.resize((2 * gray.width, 2 * gray.height))
    gray.info.clear()
    return gray


def _tesseract(image):
    # Only use an installed system executable. No source paths, temporary
    # images, shell, model downloads or executables from the library folder.
    exe = shutil.which("tesseract", path=TESSERACT_PATH)
    if not exe:
        return ""
    pixels = io.BytesIO()
    _ocr_pixels(image, 3200).save(pixels, format="PNG")
    try:
        proc = subprocess.run(
            [exe, "stdin", "stdout"], input=pixels.getvalue(), stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, timeout=20, check=True,
            env={"PATH": TESSERACT_PATH, "OMP_THREAD_LIMIT": "2"},
        )
    except (OSError, subprocess.SubprocessError):
        return ""
    return proc.stdout.decode("utf-8", "replace").strip()


def _ocr(image):
    if min(image.size) < 16:
        return ""
    if os.name != "nt":
        return _tesseract(image)
    from winrt.windows.graphics.imaging import BitmapPixelFormat, SoftwareBitmap
    from winrt.windows.media.ocr import OcrEngine
    from winrt.windows.storage.streams import Buffer

    engine = OcrEngine.try_create_from_user_profile_languages()
    if engine is None:
        return ""
    gray = _ocr_pixels(image, min(3200, OcrEngine.max_image_dimension))
    data = Buffer(gray.width * gray.height)
    data.length = data.capacity
    memoryview(data)[:] = gray.tobytes()
    bitmap = SoftwareBitmap.create_copy_from_buffer(data, BitmapPixelFormat.GRAY8, *gray.size)
    try:
        result = engine.recognize_async(bitmap).get()
        language = engine.recognizer_language
        if language.layout_direction.value != 0 or language.language_tag[:2] in {"zh", "ja"}:
            return "\n".join(line.text for line in result.lines)
        return _layout(result.lines)
    finally:
        bitmap.close()


def _passages(text, page=None):
    text = text.strip()
    start = 0
    while start < len(text):
        stop = min(start + 1200, len(text))
        if stop < len(text):
            split = text.rfind("\n", start + 480, stop)
            if split < 0:
                split = text.rfind(" ", start + 480, stop)
            if split > 0:
                stop = split
        yield MediaPart(text[start:stop], page=page)
        start = stop
        while start < len(text) and text[start].isspace():
            start += 1


def _pdf(path):
    import pypdfium2 as pdfium

    # Use one local handle. Never open links, attachments or form actions.
    # A PDFium bitmap owns the memory used by its Pillow view during OCR.
    with path.open("rb") as f:
        if b"%PDF-" not in f.read(1024):
            raise ValueError("Invalid PDF header")
        f.seek(0)
        try:
            document = pdfium.PdfDocument(f)
        except pdfium.PdfiumError as exc:
            if exc.err_code == pdfium.raw.FPDF_ERR_PASSWORD:
                raise ValueError("Password-protected PDF") from exc
            raise ValueError("Unreadable PDF") from exc
        with document:
            for number in range(len(document)):
                with closing(document[number]) as page:
                    with closing(page.get_textpage()) as layer:
                        text = layer.get_text_bounded().replace("\r\n", "\n").strip()
                    size = page.get_size()
                    if len(text) < 48 and all(math.isfinite(n) and n > 0 for n in size):
                        scale = min(3, 3000 / max(size))
                        with closing(page.render(
                            scale=scale, grayscale=True, may_draw_forms=False,
                            draw_annots=False, limit_image_cache=True,
                        )) as bitmap:
                            ocr = _ocr(bitmap.to_pil())
                        if ocr and ocr not in text:
                            text = ocr if text in ocr else f"{text}\n{ocr}"
                yield from _passages(text, number + 1)


def _office(path):
    """Read OOXML and OpenDocument parts. Never follow relationships or execute macros."""
    from defusedxml.ElementTree import fromstring

    remaining = 96 * 1024 * 1024
    with ZipFile(path) as package:

        def read(name):
            nonlocal remaining
            item = package.getinfo(name)
            if item.file_size > min(remaining, 32 * 1024 * 1024):
                raise ValueError("Office XML exceeds the decompression budget")
            remaining -= item.file_size
            return fromstring(package.read(item), forbid_dtd=True)

        def strings(node):
            return "".join(e.text or "" for e in node.findall(".//{*}t"))

        def numbered(prefix):
            pattern = re.compile(prefix + r"(\d+)\.xml")
            matches = [(int(m[1]), n) for n in package.namelist() if (m := pattern.fullmatch(n))]
            return sorted(matches)

        ext = path.suffix.lower()
        if ext in {".odt", ".odp", ".ods"}:
            body = read("content.xml")
            pages = ({".odp": "page", ".ods": "table"}).get(ext)
            sections = body.iterfind(f".//{{*}}{pages}") if pages else (body,)
            for number, section in enumerate(sections, 1):
                paragraphs = (
                    "".join(p.itertext())
                    for p in section.iter()
                    if p.tag.rsplit("}", 1)[-1] in {"h", "p"}
                )
                yield from _passages("\n".join(paragraphs), number if pages else None)
            return
        if ext == ".xlsx":
            shared = []
            # A tiny cell reference can expand to a long string. Enforce a
            # separate output budget before joining any rows.
            characters_left = 16 * 1024 * 1024
            if "xl/sharedStrings.xml" in package.namelist():
                shared = [strings(e) for e in read("xl/sharedStrings.xml").findall("{*}si")]
            for number, name in numbered("xl/worksheets/sheet"):
                rows = []
                for row in read(name).iterfind(".//{*}row"):
                    columns = []
                    for cell in row.findall("{*}c"):
                        value = cell.findtext("{*}v", "")
                        kind = cell.get("t")
                        if kind == "s" and value.isdecimal() and int(value) < len(shared):
                            value = shared[int(value)]
                        elif kind == "inlineStr":
                            value = strings(cell)
                        characters_left -= len(value) + 1
                        if characters_left < 0:
                            raise ValueError("Spreadsheet exceeds the text budget")
                        columns.append(value)
                    rows.append("\t".join(columns))
                yield from _passages("\n".join(rows), number)
            return
        if ext == ".docx":
            parts = [(None, "word/document.xml")]
        else:
            parts = numbered("ppt/slides/slide")
        for number, name in parts:
            body = read(name)
            paragraphs = (strings(p) for p in body.iterfind(".//{*}p"))
            yield from _passages("\n".join(paragraphs), number)


def _deny_external(*_args):
    raise ValueError("External media references are disabled")


@contextmanager
def _container(path):
    import av

    # Supply a Python file object and prohibit nested files and protocols
    # (including FFmpeg's file, HTTP, HLS and concat handlers).
    options = {
        "protocol_whitelist": "none",
        "format_whitelist": (
            "mov,mp4,m4a,3gp,3g2,mj2,m4v,matroska,webm,avi,asf,mpeg,mpegts,flv,flac,ogg,wav,mp3,aac,aiff"
        ),
    }
    with (
        path.open("rb") as f,
        av.open(f, mode="r", options=options, io_open=_deny_external) as container,
    ):
        yield container


def _frames(path):
    """Check cuts twice per second. Revisit gradual movement every five seconds."""
    with _container(path) as container:
        if not container.streams.video:
            return
        stream = container.streams.video[0]
        stream.codec_context.thread_count = 3
        base = (container.start_time or 0) / 1_000_000
        previous = selected = None
        last_sample = last_scene = -10.0
        for frame in container.decode(stream):
            seconds = max(0.0, (frame.time or 0) - base)
            if seconds - last_sample < 0.49:
                continue
            last_sample = seconds
            small = frame.reformat(128, 72, "rgb24").to_ndarray().astype(np.int16)
            changed = previous is None or np.abs(small - previous).mean() >= 23.0
            previous = small
            if not changed and seconds - last_scene < 4.99:
                continue
            # Keep the onset of an unchanged shot. Re-encoding the same slide
            # can otherwise let a slightly different compression artifact win
            # search several seconds late. Compare against the last selected
            # frame so small cumulative changes are still captured.
            if selected is not None and not changed:
                delta = np.abs(small - selected)
                if delta.mean() < 1.5 and np.mean(delta > 20) < 0.003:
                    continue
            selected = small
            last_scene = seconds
            scale = min(1, 1600 / max(frame.width, frame.height))
            image = frame.reformat(
                max(1, round(frame.width * scale)), max(1, round(frame.height * scale)), "rgb24"
            ).to_image()
            if frame.rotation:
                image = image.rotate(frame.rotation, expand=True)
            yield seconds, image


def embed_example(path: Path) -> np.ndarray:
    """Pool up to eight representative scenes from a short clip."""
    from itertools import islice

    path = _local(path)
    ext = path.suffix.lower()
    if not packs.has_pack("photos"):
        raise ValueError("Install Photos to search by example.")
    if ext in IMAGES:
        return _image_vector(_photo(path))
    if ext in VIDEOS:
        if not packs.has_pack("recordings"):
            raise ValueError("Install Recordings to search by video example.")
        vectors = [_image_vector(image) for _, image in islice(_frames(path), 8)]
        if vectors:
            return _unit(np.mean(vectors, axis=0))
    raise ValueError("Drop a readable local photo or video")


@lru_cache(maxsize=1)
def _whisper():
    directory = packs.model_dir("whisper-base")
    for file in ("model.bin", "tokenizer.json", "vocabulary.txt", "config.json"):
        if not (directory / file).is_file():
            raise FileNotFoundError("Install Recordings for speech recognition.")
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
    from faster_whisper import WhisperModel

    return WhisperModel(
        str(directory), device="cpu", compute_type="int8", cpu_threads=4, local_files_only=True
    )


def _speaker(samples: np.ndarray, centers: list[np.ndarray]) -> int | None:
    """Estimate an anonymous per-recording speaker number for a speech turn."""
    import kaldi_native_fbank as knf

    if len(samples) < 12000:
        return None
    cfg = knf.FbankOptions()
    cfg.mel_opts.num_bins = 80
    cfg.frame_opts.dither = 0
    cfg.frame_opts.window_type = "hamming"
    bank = knf.OnlineFbank(cfg)
    bank.accept_waveform(16000, (samples * 32768).tolist())
    bank.input_finished()
    mel = np.stack([bank.get_frame(i) for i in range(bank.num_frames_ready)])
    mel -= mel.mean(axis=0)
    model = _session("speaker/model.onnx")
    embedding = _unit(model.run(None, {"input_features": mel[None]})[0][0])
    scores = [float(center @ embedding) for center in centers]
    if not scores or (max(scores) < 0.38 and len(scores) < 32):
        centers.append(embedding)
        return len(centers)
    match = int(np.argmax(scores))
    centers[match] = _unit(0.8 * centers[match] + 0.2 * embedding)
    return match + 1


def _audio_chunks(container):
    """Stream bounded, overlapping mono windows with media-relative timestamps."""
    from itertools import chain

    import av

    rate = 16000
    duration = 120 * rate
    overlap = 2 * rate
    offset = None
    stream = container.streams.audio[0]
    resampler = av.AudioResampler(format="fltp", layout="mono", rate=rate)
    window = np.empty(duration, dtype=np.float32)
    used = 0
    first = True
    for raw in chain(container.decode(stream), [None]):
        if offset is None and raw is not None:
            offset = (raw.time or 0) - (container.start_time or 0) / 1_000_000
        for frame in resampler.resample(raw):
            samples = frame.to_ndarray().reshape(-1)
            while len(samples):
                n = min(len(samples), duration - used)
                window[used : used + n] = samples[:n]
                samples = samples[n:]
                used += n
                if used == duration:
                    yield offset, window, 0 if first else 1, 119
                    first = False
                    offset += (duration - overlap) / rate
                    window[:overlap] = window[-overlap:]
                    used = overlap
    if used:
        yield offset, window[:used], 0 if first else 1, float("inf")


def _turn(samples, offset, words, centers):
    speaker = _speaker(samples[int(words[0].start * 16000) : int(words[-1].end * 16000)], centers)
    prefix = f"Speaker {speaker} · " if speaker else ""
    timing = [
        {
            "word": w.word.strip(),
            "start": round(max(0, offset + w.start), 3),
            "end": round(max(0, offset + w.end), 3),
        }
        for w in words
    ]
    text = "".join(w.word for w in words).strip()
    return MediaPart(prefix + text, timing[0]["start"], timing[-1]["end"], words=timing)


def _speech(path):
    centers = []
    with _container(path) as container:
        if not container.streams.audio:
            return
        for offset, samples, lower, upper in _audio_chunks(container):
            if np.max(np.abs(samples)) < 0.0001:
                continue
            segments, _ = _whisper().transcribe(
                samples,
                word_timestamps=True,
                beam_size=3,
                vad_filter=True,
                condition_on_previous_text=False,
            )
            for segment in segments:
                words = []
                for w in segment.words or ():
                    if not lower <= (w.start + w.end) / 2 < upper:
                        continue
                    if words and (w.end - words[0].start > 5 or w.start - words[-1].end > 0.8):
                        yield _turn(samples, offset, words, centers)
                        words = []
                    words.append(w)
                if words:
                    yield _turn(samples, offset, words, centers)


def _video(path):
    # Keep just the transcript in memory. Scene passages reuse speech at the
    # same moment. A language-only hit retains its independent word timings.
    visual = packs.has_pack("photos")
    speech = list(_speech(path))
    yield from speech
    cursor = 0
    for start, image in _frames(path):
        while cursor < len(speech) and speech[cursor].end < start - 0.5:
            cursor += 1
        text = _ocr(image)
        if cursor < len(speech) and speech[cursor].start <= start + 2.0:
            text = (text + "\n" + speech[cursor].text).strip()
        yield MediaPart(
            text[:1200], start=round(start, 3),
            visual=_image_vector(image) if visual else None, preview=_preview(image)
        )


def extract(path: Path):
    path = _local(path)
    ext = path.suffix.lower()
    if ext == ".pdf":
        yield from _pdf(path)
    elif ext in DOCS:
        yield from _office(path)
    elif ext in IMAGES:
        visual = packs.has_pack("photos")
        if not visual and (ext in RAW or ext in HEIF):
            return
        image = _photo(path)
        metadata = _metadata(path) if visual and (ext != ".png" or "exif" in image.info) else ""
        text = (metadata + "\n" + _ocr(image)).strip()
        parts = _passages(text)
        first = next(parts, MediaPart(""))
        if visual:
            first.visual = _image_vector(image)
        first.preview = _preview(image)
        yield first
        yield from parts
    elif ext in VIDEOS and packs.has_pack("recordings"):
        yield from _video(path)
    elif ext in AUDIO and packs.has_pack("recordings"):
        yield from _speech(path)
