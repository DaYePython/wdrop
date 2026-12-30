import argparse
import base64
import contextlib
import io
import json
import logging
import os
import sys
from pathlib import Path

PACKAGE_ROOT = (
    Path(sys.executable).resolve().parent.parent.parent
    if getattr(sys, "frozen", False)
    else Path(__file__).resolve().parent
)
os.environ.setdefault("PADDLE_PDX_CACHE_HOME", str(PACKAGE_ROOT / "models" / ".cache"))

protocol_output = sys.stdout
DETECTION_MODEL = "PP-OCRv6_medium_det"
RECOGNITION_MODEL = "PP-OCRv6_medium_rec"


def model_root():
    if getattr(sys, "frozen", False):
        return PACKAGE_ROOT / "models"
    return Path(__file__).resolve().parent / "models"


def create_engine(offline):
    with contextlib.redirect_stdout(sys.stderr):
        from paddleocr import PaddleOCR

    root = model_root()
    options = {
        "ocr_version": "PP-OCRv6",
        "lang": "ch",
        "engine": "onnxruntime",
        "device": "cpu",
        "text_detection_model_name": DETECTION_MODEL,
        "text_recognition_model_name": RECOGNITION_MODEL,
        "use_doc_orientation_classify": False,
        "use_doc_unwarping": False,
        "use_textline_orientation": False,
    }
    if offline:
        detection = root / DETECTION_MODEL
        recognition = root / RECOGNITION_MODEL
        if not detection.is_dir() or not recognition.is_dir():
            raise RuntimeError("PP-OCRv6 medium models are missing from the plugin package")
        options["text_detection_model_dir"] = str(detection)
        options["text_recognition_model_dir"] = str(recognition)
    return PaddleOCR(**options)


def decode_image(request):
    from PIL import Image

    encoded = base64.b64decode(request["imageBase64"], validate=True)
    if request["format"] == "gray8":
        width = request["width"]
        height = request["height"]
        if width <= 0 or height <= 0 or len(encoded) != width * height:
            raise ValueError("Invalid grayscale image dimensions")
        return Image.frombytes("L", (width, height), encoded).convert("RGB")
    with Image.open(io.BytesIO(encoded)) as source:
        return source.convert("RGB")


def result_payload(result):
    payload = result.json
    if callable(payload):
        payload = payload()
    if isinstance(payload, str):
        payload = json.loads(payload)
    return payload.get("res", payload)


def coordinate(value):
    if hasattr(value, "tolist"):
        return value.tolist()
    return value


def detected_words(payload, width, height):
    texts = payload.get("rec_texts", payload.get("textline_rec_texts", []))
    polygons = payload.get("rec_polys", payload.get("textline_polys", []))
    boxes = payload.get("rec_boxes", [])
    found = []
    for index, text in enumerate(texts):
        text = str(text).strip()
        if not text:
            continue
        if index < len(polygons):
            points = coordinate(polygons[index])
            xs = [float(point[0]) for point in points]
            ys = [float(point[1]) for point in points]
            left, top, right, bottom = min(xs), min(ys), max(xs), max(ys)
        elif index < len(boxes):
            left, top, right, bottom = [float(value) for value in coordinate(boxes[index])]
        else:
            continue
        if right <= left or bottom <= top:
            continue
        found.append(
            {
                "text": text,
                "left": max(0.0, min(1.0, left / width)),
                "top": max(0.0, min(1.0, top / height)),
                "right": max(0.0, min(1.0, right / width)),
                "bottom": max(0.0, min(1.0, bottom / height)),
            }
        )
    for word in found:
        word["width"] = max(0.0, word.pop("right") - word["left"])
        word["height"] = max(0.0, word.pop("bottom") - word["top"])
    found.sort(key=lambda word: (word["top"], word["left"]))
    lines = []
    for word in found:
        word_bottom = word["top"] + word["height"]
        matching_line = next(
            (
                line
                for line in lines
                if min(line["bottom"], word_bottom) - max(line["top"], word["top"])
                >= 0.3 * min(line["bottom"] - line["top"], word["height"])
            ),
            None,
        )
        if matching_line is None:
            matching_line = {"top": word["top"], "bottom": word_bottom, "words": []}
            lines.append(matching_line)
        else:
            matching_line["top"] = min(matching_line["top"], word["top"])
            matching_line["bottom"] = max(matching_line["bottom"], word_bottom)
        matching_line["words"].append(word)
    lines.sort(key=lambda line: line["top"])
    for line_index, line in enumerate(lines):
        line["words"].sort(key=lambda word: word["left"])
        for word in line["words"]:
            word["line"] = line_index
    words = [
        {key: word[key] for key in ("text", "line", "left", "top", "width", "height")}
        for line in lines
        for word in line["words"]
    ]
    text_lines = []
    for line in lines:
        parts = []
        for word in line["words"]:
            value = word["text"]
            if parts and parts[-1][-1:].isascii() and value[:1].isascii():
                if parts[-1][-1:].isalnum() and value[:1].isalnum():
                    parts.append(" ")
            parts.append(value)
        text_lines.append("".join(parts))
    return "\n".join(text_lines), words


def recognize(engine, request):
    import numpy as np

    image = decode_image(request)
    results = list(engine.predict(np.asarray(image)))
    if not results:
        return {"requestId": request["requestId"], "text": "", "words": []}
    payload = result_payload(results[0])
    text, words = detected_words(payload, image.width, image.height)
    return {"requestId": request["requestId"], "text": text, "words": words}


def prepare():
    import numpy as np

    engine = create_engine(False)
    engine.predict(np.full((128, 256, 3), 255, dtype=np.uint8))


def run_stdio():
    with contextlib.redirect_stdout(sys.stderr):
        engine = create_engine(True)
    for line in sys.stdin:
        try:
            request = json.loads(line)
            with contextlib.redirect_stdout(sys.stderr):
                response = recognize(engine, request)
        except Exception as error:
            request_id = None
            try:
                request_id = json.loads(line).get("requestId")
            except Exception:
                pass
            response = {
                "requestId": request_id,
                "text": "",
                "words": [],
                "error": str(error),
            }
        protocol_output.write(json.dumps(response, ensure_ascii=False, separators=(",", ":")) + "\n")
        protocol_output.flush()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--stdio", action="store_true")
    parser.add_argument("--prepare", action="store_true")
    options = parser.parse_args()
    logging.basicConfig(stream=sys.stderr, level=logging.WARNING)
    if options.prepare:
        prepare()
    elif options.stdio:
        run_stdio()
    else:
        parser.error("choose --stdio or --prepare")


if __name__ == "__main__":
    main()
