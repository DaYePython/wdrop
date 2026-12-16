#!/usr/bin/env python3
"""Measure corresponding Swift and GPUI app windows without a display server."""
import argparse
import json
from pathlib import Path

from PIL import Image, ImageChops, ImageStat

VARIANTS = ('en-Light', 'en-Dark', 'zh-Hans-Light', 'zh-Hans-Dark')
SHEETS = ('Empty', 'ClipboardSheet', 'MultiSheet', 'ShelfSheet', 'LibrarySheet',
          'PopulatedLibrarySheet', 'DropMode')
SETTINGS = ('general', 'sheet', 'clipboard', 'shelfAndLibrary', 'storage', 'privacy',
            'classification', 'categories', 'models', 'agentAccess')
EXTRA_ONBOARDING = ('OnboardingDisk', 'OnboardingGranted')
SCREENS = SHEETS + ('EditCard', 'Onboarding', 'Library', 'List', 'InspectorGrid',
                    'InspectorMulti', 'InspectorList', 'History') + SETTINGS


def load(path, name, compact=False):
    with Image.open(path) as source:
        width, height = source.size
        if name in SHEETS:
            scale = height // 316
            valid = height == scale * 316
        elif name == 'EditCard' or name.startswith('Onboarding'):
            # Native title bars and the two editors have different heights.
            scale = 2 if width >= 880 else 1
            valid = width // scale in ((480, 560) if name == 'EditCard' else (440,))
        elif compact:
            scale = 2 if height >= 960 else 1
            valid = height == 480 * scale and width // scale in (760, 975)
        else:
            scale = width // 1120
            valid = (width, height) == (1120 * scale, 720 * scale)
        if not valid or scale not in (1, 2) or width % scale or height % scale:
            raise ValueError(f'{path} has unexpected geometry {source.size}')
        image = source.convert('RGBA')
    if image.getbbox() is None or all(lo == hi for lo, hi in image.getextrema()):
        raise ValueError(f'{path} is blank')
    return image, scale


def measure(swift, rust, name, output, diff, compact=False):
    left, a = load(swift, name, compact)
    right, b = load(rust, name, compact)
    original = [left.size, right.size]
    common = min(a, b)
    if a > common:
        left = left.reduce(a // common)
    if b > common:
        right = right.reduce(b // common)
    width = min(left.width, right.width)
    height = min(left.height, right.height)
    area = width * height
    bounds = (0, 0, width, height)
    delta = ImageChops.difference(left.crop(bounds), right.crop(bounds))
    red, green, blue, alpha = delta.split()
    peak = ImageChops.lighter(ImageChops.lighter(red, green), ImageChops.lighter(blue, alpha))
    peak.save(output / diff)
    return dict(original_px=original, scales=[a, b], pixels_per_point=common,
                measured_px=[width, height], diff=diff, peak=peak.getextrema()[1],
                changed_pixels=area - peak.histogram()[0],
                mean_abs_rgba=ImageStat.Stat(delta).mean,
                excluded_pixels=[im.width * im.height - area for im in (left, right)])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('swift', type=Path, help='reference root or swift-refs.json')
    parser.add_argument('rust', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--variant', action='append', choices=VARIANTS)
    parser.add_argument('--screen', action='append', choices=SCREENS + EXTRA_ONBOARDING)
    parser.add_argument('--exact', action='store_true', help='fail on any delta or excluded area')
    parser.add_argument('--compact', action='store_true', help='compare the compact manager window')
    args = parser.parse_args()
    refs = json.loads(args.swift.read_text()) if args.swift.is_file() else None
    if args.compact and args.screen and any(name not in SETTINGS for name in args.screen):
        parser.error('--compact supports the ten settings screens only')
    screens = args.screen or (SETTINGS if args.compact else SCREENS)
    subfolder = Path('compact') if args.compact else Path()
    args.output.mkdir(exist_ok=True, parents=True)
    pairs = []
    failures = differences = 0
    for variant in args.variant or VARIANTS:
        for name in screens:
            key = f'swift-{variant}/{subfolder / name}'
            rust = args.rust / f'rust-{variant}' / subfolder / f'{name}.png'
            pair = dict(variant=variant, screen=name, rust=str(rust))
            pairs.append(pair)
            try:
                swift = args.swift / f'swift-{variant}/screens' / subfolder / f'{name}.png'
                if refs is not None:
                    record = refs[key]
                    if record['ok'] is not True:
                        raise ValueError(f'Rejected reference {key}')
                    swift = Path(record['path'])
                    if not swift.is_absolute():
                        swift = args.swift.parent / swift
                pair['swift'] = str(swift)
                pair.update(measure(swift, rust, name, args.output,
                                    f'{variant}-{name}.diff.png', args.compact))
                differences += bool(pair['changed_pixels'] or any(pair['excluded_pixels']))
            except (KeyError, TypeError, ValueError, OSError) as error:
                pair['error'] = str(error)
                failures += 1
                print(key, error)
    report = dict(alignment='top left, box reduction to lower backing scale, common rectangle',
                  masks=[], channels='absolute RGBA, diff shows max channel',
                  measured=len(pairs) - failures, differences=differences, failures=failures,
                  pairs=pairs)
    (args.output / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(f"{report['measured']}/{len(pairs)} measured, {differences} differ, {failures} unavailable")
    return 2 if failures else int(args.exact and differences > 0)


if __name__ == '__main__':
    raise SystemExit(main())
