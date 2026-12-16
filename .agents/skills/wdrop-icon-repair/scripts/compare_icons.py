"""Measure single-glyph crops from two same-scale wdrop screenshots."""

import argparse
from pathlib import Path

from PIL import Image, ImageChops


def read_crop(path, box):
    left, top, right, bottom = box
    with Image.open(path) as image:
        if not (0 <= left < right <= image.width and 0 <= top < bottom <= image.height):
            raise ValueError(f"{path}: invalid crop {box} for image {image.size}")
        return image.crop(box).convert("RGB")


def measure(crop, threshold, path):
    # Corners can lie outside the rounded button even for a centered crop.
    background = Image.new("RGB", crop.size, crop.getpixel((0, crop.height // 2)))
    contrast = ImageChops.difference(crop, background).convert("L")
    mask = contrast.point(lambda value: 255 if value > threshold else 0)
    bounds = mask.getbbox()
    if bounds is None:
        raise ValueError(f"{path}: no glyph above threshold {threshold}")

    left, top, right, bottom = bounds
    dx = (left + right - crop.width) / 2
    dy = (top + bottom - crop.height) / 2
    print(
        f"{path}: bounds={bounds} size={right - left}×{bottom - top}px "
        f"offset=({dx:+g}, {dy:+g})px"
    )
    if left == 0 or top == 0 or right == crop.width or bottom == crop.height:
        print("  Mask touches crop edge. Check the crop, background and threshold.")
    return mask


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path)
    parser.add_argument("second", type=Path)
    edges = ("LEFT", "TOP", "RIGHT", "BOTTOM")
    parser.add_argument(
        "--box", type=int, nargs=4, metavar=edges, required=True,
        help="Crop in screenshot pixels, right and bottom exclusive",
    )
    parser.add_argument(
        "--second-box", type=int, nargs=4, metavar=edges,
        help="Override the crop for the second image",
    )
    parser.add_argument(
        "--threshold", type=int, default=8,
        help="Contrast cutoff relative to the middle of the left edge (default 8)",
    )
    parser.add_argument("--rotate-first", action="store_true", help="Compare after a 90° clockwise turn")
    parser.add_argument("--preview", type=Path, help="Save the two original crops side by side at 8×")
    args = parser.parse_args()
    if not 0 <= args.threshold < 255:
        parser.error("threshold must be between 0 and 254")

    try:
        first = read_crop(args.first, args.box)
        second = read_crop(args.second, args.second_box or args.box)
        if first.size != second.size:
            parser.error("use equally sized crops centered on the two controls")
        if args.rotate_first and first.width != first.height:
            parser.error("rotation requires square crops")

        first_mask = measure(first, args.threshold, args.first)
        second_mask = measure(second, args.threshold, args.second)
        reference = first
        if args.rotate_first:
            reference = first.transpose(Image.Transpose.ROTATE_270)
            first_mask = first_mask.transpose(Image.Transpose.ROTATE_270)
        changed = ImageChops.difference(first_mask, second_mask).histogram()[255]
        rgb_delta = ImageChops.difference(reference, second)
        max_delta = max(high for _, high in rgb_delta.getextrema())
        print(f"mask_changed_pixels={changed} max_rgb_delta={max_delta}")

        if args.preview:
            if args.preview.resolve() in (args.first.resolve(), args.second.resolve()):
                parser.error("preview path must differ from the input screenshots")
            preview = Image.new("RGB", (first.width * 2, first.height))
            preview.paste(first, (0, 0))
            preview.paste(second, (first.width, 0))
            zoom = preview.resize((preview.width * 8, preview.height * 8), Image.Resampling.NEAREST)
            zoom.save(args.preview, format="PNG")
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
