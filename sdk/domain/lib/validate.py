"""Validate instances against the SDK's JSON Schemas in one process.

Reads a JSON list of {"schema": <file in the SDK's schemas directory, or a schema of the
package itself>, "instance": ..., "label": ...} from stdin and writes a list of the same length: null for a valid instance,
otherwise the first error with its label and where it is in the instance.
"""
import json
import sys
from pathlib import Path

try:
    import jsonschema
    from referencing import Registry, Resource
except ImportError:  # The kernel's own check scripts need the same package.
    raise SystemExit("需要 jsonschema：python3 -m pip install jsonschema")

schemas = Path(sys.argv[1])
base = "https://devdesk.invalid/schemas/"
# Resolve only the local SDK documents, including workflow -> RPC -> source references.
registry = Registry().with_resources(
    (base + path.name, Resource.from_contents(json.loads(path.read_text())))
    for path in schemas.glob("*.schema.json")
)
validators = {}


def validator(name):
    if isinstance(name, dict):
        return jsonschema.Draft202012Validator(name)
    if name not in validators:
        schema = registry.contents(base + name)
        validators[name] = jsonschema.validators.validator_for(schema)(
            {"$ref": base + name}, registry=registry,
        )
    return validators[name]


results = []
for item in json.load(sys.stdin):
    error = next(validator(item["schema"]).iter_errors(item["instance"]), None)
    if error is None:
        results.append(None)
        continue
    where = "/".join(str(part) for part in error.absolute_path)
    results.append(f"{item.get('label') or item['schema']}: {where} {error.message}")
print(json.dumps(results, ensure_ascii=False))
