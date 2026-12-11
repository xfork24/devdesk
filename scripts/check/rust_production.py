"""Rust source shared by the production boundary and RPC inventory guards."""
from collections import defaultdict, deque
from functools import cached_property
from pathlib import Path
import re

# Only syntax that can hide an attribute or delimiter needs special lexing.
TOKEN = re.compile(
    r'\s+|//[^\n]*|/\*|(?:br|cr|r)(?P<hashes>\#*)"'
    r'|(?:[bc])?"(?:\\[\s\S]|[^"\\])*"'
    r"|b?'(?:\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|[^\n])|[^'\\\n])'"
    r'|(?:r\#)?\w+|[^\s]'
)
BLOCK_COMMENT = re.compile(r'/\*|\*/')
IDENTIFIER = re.compile(r'(?:r#)?[^\W\d]\w*')
STRING = re.compile(r'"([^"\\]*)"|r(?P<raw>\#*)"(?P<body>.*)"(?P=raw)', re.S)


def tokens(source):
    position = 0
    while position < len(source):
        match = TOKEN.match(source, position)
        end = match.end()
        value = match[0]
        if value.startswith('/*'):
            depth = 1
            while depth and (comment := BLOCK_COMMENT.search(source, end)):
                depth += 1 if comment[0] == '/*' else -1
                end = comment.end()
            if depth:
                end = len(source)
        elif not (value.isspace() or value.startswith('//')):
            if match['hashes'] is not None:
                closing = '"' + match['hashes']
                found = source.find(closing, end)
                end = len(source) if found < 0 else found + len(closing)
            yield source[position:end], position, end
        position = end


def string_value(token):
    match = STRING.fullmatch(token)
    return None if match is None else match[1] if match[1] is not None else match['body']


def cfg_arguments(tokens):
    """Split cfg arguments on outer commas."""
    depth, start = 0, 0
    for index, token in enumerate(tokens):
        if token == ',' and depth == 0:
            yield tokens[start:index]
            start = index + 1
        depth += (token == '(') - (token == ')')
    if start < len(tokens):
        yield tokens[start:]


def cfg_value(expression, test=False):
    """Evaluate a cfg for the test flag. Unknown platform/features stay possible."""
    if expression == ['test']:
        return test
    if len(expression) < 3 or expression[1] != '(' or expression[-1] != ')':
        return None
    arguments = [cfg_value(arg, test) for arg in cfg_arguments(expression[2:-1])]
    match expression[0]:
        case 'all':
            return False if False in arguments else None if None in arguments else True
        case 'any':
            return True if True in arguments else None if None in arguments else False
        case 'not' if len(arguments) == 1 and arguments[0] is not None:
            return not arguments[0]
    return None


class RustSource:
    def __init__(self, source):
        self.source = source
        self.tokens = list(tokens(source))
        self.values = [value for value, _, _ in self.tokens]
        self.groups, stack = {}, []
        for index, value in enumerate(self.values):
            if value in ('(', '[', '{'):
                stack.append(index)
            elif value in (')', ']', '}') and stack:
                self.groups[stack.pop()] = index

    def item_end(self, start, end):
        # An associated type binding in an impl's generic arguments is not an
        # initializer. Conversely, an initializer or use group ends at ';'.
        block_items = {'fn', 'impl', 'struct', 'enum', 'union', 'trait', 'mod',
                       'if', 'match', 'unsafe', 'async', 'loop', 'while', 'for'}
        terminated = {'use', 'let', 'type', 'static', '='}
        declaration = next(
            (self.values[index] for index in self.level(start, end)
             if self.values[index] in block_items | terminated | {';', ',', '{'}),
            None,
        )
        angle = 0
        for index in self.level(start, end):
            value = self.values[index]
            if value == ';':
                return index + 1
            if declaration not in terminated:
                # For declarations, balance generic arguments such as <T, {N}>.
                # An arrow's '>' is part of the return type, including in bounds.
                if value == '<' and declaration in {'fn', 'impl', 'struct', 'enum', 'union', 'trait'}:
                    angle += 1
                elif value == '>' and angle and self.values[index - 1] != '-':
                    angle -= 1
                elif angle == 0:
                    if value == ',' and declaration not in block_items:
                        return index + 1
                    if value == '{':
                        return self.groups[index] + 1
        return end

    def level(self, start, end):
        while start < end:
            yield start
            start = self.groups.get(start, start) + 1

    def walk(self, start, end, inline=(), excluded=False, inherited_paths=(), inherited_default=False):
        """Yield excluded spans and out-of-line module declarations."""
        index = start
        while index < end:
            begin = index
            paths, inherited_paths = list(inherited_paths), ()
            path = None
            default_test_only, inherited_default = inherited_default, False
            keep = not excluded
            while self.values[index:index + 2] in (['#', '['], ['#', '!']):
                inner = self.values[index + 1] == '!'
                bracket = index + 1 + inner
                if self.values[bracket:bracket + 1] != ['['] or bracket not in self.groups:
                    break
                stop = self.groups[bracket]
                attr = self.values[bracket + 1:stop]
                if attr[:2] == ['cfg', '('] and attr[-1:] == [')']:
                    keep = keep and cfg_value(attr[2:-1]) is not False
                elif attr in (['test'], ['bench']) or attr[:4] == ['tokio', ':', ':', 'test']:
                    keep = False
                elif attr[:2] == ['path', '='] and len(attr) == 3:
                    path = string_value(attr[2])
                elif attr[:2] == ['cfg_attr', '('] and attr[-1:] == [')']:
                    conditional = list(cfg_arguments(attr[2:-1]))
                    if conditional:
                        condition, *attributes = conditional
                        production_condition = cfg_value(condition)
                        for conditional_attr in attributes:
                            if conditional_attr[:2] == ['path', '='] and len(conditional_attr) == 3:
                                paths.append((string_value(conditional_attr[2]), production_condition is False))
                                if production_condition is True:
                                    default_test_only = True
                            if (production_condition is True and conditional_attr[:2] == ['cfg', '(']
                                    and conditional_attr[-1:] == [')']
                                    and cfg_value(conditional_attr[2:-1]) is False):
                                keep = False
                index = stop + 1
                if inner and not keep:
                    if not excluded:
                        yield ('span', (begin, end))
                    excluded = True
                if index >= end:
                    return
            if path is not None:
                paths.append((path, False))
                default_test_only = None
            if not keep and not excluded:
                after = self.item_end(index, end)
                yield ('span', (begin, after))
                yield from self.walk(index, after, inline, excluded=True, inherited_paths=paths, inherited_default=default_test_only)
                index = after
                continue
            if self.values[index] == 'pub':
                index += 1
                if self.values[index:index + 1] == ['(']:
                    index = self.groups[index] + 1
            if (index + 2 < end and self.values[index] == 'mod'
                    and IDENTIFIER.fullmatch(self.values[index + 1])):
                name, delimiter = self.values[index + 1:index + 3]
                name = name.removeprefix('r#')
                if delimiter == ';':
                    for alternative_path, test_path in paths:
                        yield ('module', (alternative_path, name, inline, excluded or test_path))
                    if default_test_only is not None:
                        # A conditional path may leave the default module active.
                        yield ('module', (None, name, inline, excluded or default_test_only))
                    index += 3
                    continue
                if delimiter == '{' and index + 2 in self.groups:
                    last = self.groups[index + 2]
                    yield from self.walk(index + 3, last, (*inline, name), excluded)
                    index = last + 1
                    continue
            if index in self.groups:
                last = self.groups[index]
                yield from self.walk(index + 1, last, inline, excluded)
                index = last + 1
            else:
                index += 1

    @cached_property
    def structure(self):
        return list(self.walk(0, len(self.tokens)))

    @cached_property
    def production(self):
        result = []
        current = 0
        for kind, data in self.structure:
            if kind != 'span':
                continue
            first, after = data
            if after <= first:
                continue
            start, end = self.tokens[first][1], self.tokens[after - 1][2]
            result.append(self.source[current:start])
            result.append(re.sub(r'[^\n]', ' ', self.source[start:end]))
            current = end
        return ''.join(result) + self.source[current:]


def module_file(parent: Path, path_attribute, name, inline):
    base = parent.parent if parent.name in {'mod.rs', 'main.rs', 'lib.rs'} else parent.parent / parent.stem
    if path_attribute:
        owner = base.joinpath(*inline) if inline else parent.parent
        return (owner / path_attribute).resolve()
    base = base.joinpath(*inline)
    for candidate in (base / f'{name}.rs', base / name / 'mod.rs'):
        if candidate.exists():
            return candidate.resolve()
    return None


class ProductionSources:
    def __init__(self, paths):
        self.rust, declarations = {}, {}
        for path in paths:
            if path.suffix != '.rs':
                continue
            path = path.resolve()
            source = RustSource(path.read_text())
            self.rust[path] = source.production
            declarations[path] = [data for kind, data in source.structure if kind == 'module']
        self.test_only = self.test_only_modules(declarations)

    def test_only_modules(self, declarations):
        """Keep a module if any path can reach it outside cfg(test)."""
        incoming, edges = set(), defaultdict(list)
        for path, modules in declarations.items():
            for path_attribute, name, inline, excluded in modules:
                target = module_file(path, path_attribute, name, inline)
                if target in declarations:
                    incoming.add(target)
                    edges[path].append((target, excluded))
        queue = deque((path, False) for path in self.rust if path not in incoming
                      or path.name in {'lib.rs', 'main.rs', 'build.rs'})
        reached = set()
        while queue:
            current, excluded = queue.popleft()
            if (current, excluded) in reached:
                continue
            reached.add((current, excluded))
            queue.extend((target, excluded or test_edge) for target, test_edge in edges[current])
        return {path for path in self.rust if (path, True) in reached and (path, False) not in reached}

    def text(self, path):
        path = path.resolve()
        if path in self.test_only:
            return ''
        return self.rust[path] if path in self.rust else path.read_text()
