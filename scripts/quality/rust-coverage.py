"""Summarize LLVM line coverage for mapped production lines and report source gaps."""

from collections import defaultdict
import json
from pathlib import Path
import sys

from run import PLAN, ROOT, git, lookup, write_json

sys.path.insert(0, str(ROOT / 'scripts/check'))
from rust_production import ProductionSources


def lcov_records(text):
    source = None
    counts = {}
    for line in text.splitlines():
        if line.startswith('SF:'):
            source = Path(line[3:])
        elif line.startswith('DA:'):
            line_number, count, *_ = line[3:].split(',')
            index = int(line_number) - 1
            counts[index] = max(counts.get(index, 0), int(count))
        elif line == 'end_of_record':
            if source is not None:
                yield source, counts
            source, counts = None, {}


def summary(output):
    tracked = [ROOT / file for file in git('ls-files', '-z', '--', 'crates').decode().split('\0')
               if '/src/' in file and file.endswith('.rs') and (ROOT / file).is_file()]
    corpus = ProductionSources(tracked)
    sources = {path.relative_to(ROOT).as_posix(): path for path in tracked
               if path not in corpus.test_only}
    files = defaultdict(dict)
    for path, counts in lcov_records((output / 'rust-coverage.lcov').read_text()):
        relative = (ROOT / path).resolve()
        if not relative.is_relative_to(ROOT):
            continue
        name = relative.relative_to(ROOT).as_posix()
        if name not in sources:
            continue
        for index, count in counts.items():
            files[name][index] = max(files[name].get(index, 0), count)
    if not files:
        raise ValueError('LLVM coverage contains no crate production files')
    groups = defaultdict(lambda: {'covered': 0, 'lines': 0, 'mapped_files': 0, 'unmapped_files': 0})
    rows = {}
    for name, path in sources.items():
        source = corpus.text(path).splitlines()
        mapped = [count for index, count in files[name].items()
                  if 0 <= index < len(source) and source[index].strip()]
        row = {'covered': sum(count > 0 for count in mapped), 'lines': len(mapped),
               'mapped_files': int(bool(mapped)), 'unmapped_files': int(not mapped)}
        rows[name] = row
        for key in ('total', name.split('/')[1], *lookup(name)):
            for field, value in row.items():
                groups[key][field] += value
    for module in PLAN['modules']:
        if not groups[module]['lines']:
            del groups[module]
    result = {'groups': groups, 'files': rows, 'scope': 'Mapped Rust production lines only, excluding cfg(test)'}
    write_json(output / 'rust-production-coverage.json', result)
    print(json.dumps(groups['total']))


if __name__ == '__main__':
    summary(Path(sys.argv[1]).resolve())
