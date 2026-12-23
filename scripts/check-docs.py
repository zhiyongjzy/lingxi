#!/usr/bin/env python3
"""Check the canonical Markdown layout and repository-relative links."""
from pathlib import Path
import re
import sys
import unicodedata
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
LINK = re.compile(r'!?\[[^\]\n]*\]\((<[^>\n]+>|[^)\s]+)(?:[^)\n]*)\)')


def prose(text):
    result = []
    fence = None
    for line in text.splitlines():
        marker = re.match(r'^\s*(`{3,}|~{3,})', line)
        if marker:
            value = marker[1][0]
            fence = None if fence == value else value if fence is None else fence
            continue
        if fence is None:
            result.append(line)
    return '\n'.join(result)


def anchors(text):
    names, counts = set(), {}
    for title in re.findall(r'^#{1,6}\s+(.+?)\s*#*$', prose(text), re.M):
        title = re.sub(r'\[([^]]+)\]\([^)]*\)', r'\1', title)
        title = re.sub(r'<[^>]+>', '', title).lower()
        slug = re.sub(r'\s+', '-', ''.join(c for c in title if c.isspace() or c in '-_' or unicodedata.category(c)[0] in 'LNM'))
        count = counts.get(slug, 0)
        names.add(slug if count == 0 else f'{slug}-{count}')
        counts[slug] = count + 1
    names.update(re.findall(r'<a\s+(?:name|id)=["\']([^"\']+)', text))
    return names


def main():
    errors = []
    extra = [p.name for p in ROOT.glob('*.md') if p.name != 'README.md']
    if extra:
        errors.append('Root Markdown must be README.md only: ' + ', '.join(extra))
    files = [ROOT / 'README.md', *sorted((ROOT / 'docs').rglob('*.md'))]
    links = 0
    for source in files:
        text = prose(source.read_text())
        targets = LINK.findall(text) + re.findall(r'^\[[^\]\n]+\]:\s*(\S+)', text, re.M)
        for raw in targets:
            value = raw[1:-1] if raw.startswith('<') else raw
            parsed = urlsplit(value)
            if parsed.scheme or parsed.netloc:
                continue
            target = (source.parent / unquote(parsed.path)).resolve() if parsed.path else source
            links += 1
            if not target.is_relative_to(ROOT):
                errors.append(f'{source.relative_to(ROOT)}: link escapes repository: {raw}')
            elif not target.exists():
                errors.append(f'{source.relative_to(ROOT)}: missing {raw}')
            elif parsed.fragment and target.suffix == '.md' and unquote(parsed.fragment) not in anchors(target.read_text()):
                errors.append(f'{source.relative_to(ROOT)}: missing anchor {raw}')
    if errors:
        print('\n'.join(errors), file=sys.stderr)
        return 1
    print(f'Checked {len(files)} Markdown documents and {links} repository links.')
    return 0


if __name__ == '__main__':
    sys.exit(main())
