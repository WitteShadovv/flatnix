# SPDX-License-Identifier: GPL-3.0-or-later
"""The part of JSON Schema (draft 2020-12) that tests/apps/*.schema.json
use, for the unit tests: they check that what the app matrix's code writes
matches its schemas without a library outside the standard library.
`just json-lint` checks the schemas and the examples with check-jsonschema.

  errors(instance, schema) -> ["<path>: <message>", ...]
"""

import re
from typing import Any

_TYPES = {
    "object": dict,
    "array": list,
    "string": str,
    "boolean": bool,
    "null": type(None),
}


def _is(value: Any, name: str) -> bool:
    if name == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if name == "number":
        return isinstance(value, (int, float)) and not isinstance(value, bool)
    return isinstance(value, _TYPES[name])


def errors(inst: Any, schema: dict[str, Any], root: dict[str, Any] | None = None) -> list[str]:
    return list(_check(inst, schema, root or schema, "$"))


def _check(inst: Any, s: dict[str, Any], root: dict[str, Any], path: str):  # noqa: C901
    if "$ref" in s:
        ref = s["$ref"]
        if not ref.startswith("#/"):
            raise ValueError(f"unsupported $ref {ref}")
        target: Any = root
        for part in ref[2:].split("/"):
            target = target[part]
        yield from _check(inst, target, root, path)
    known = {
        "$schema", "$id", "$ref", "$defs", "title", "description", "type", "enum", "const",
        "required", "properties", "additionalProperties", "items", "oneOf", "not", "if",
        "then", "else", "pattern", "minimum", "maximum", "minLength", "minItems",
        "minProperties", "propertyNames", "dependentRequired",
    }  # fmt: skip
    unknown = set(s) - known
    if unknown:
        raise ValueError(f"unsupported keywords {sorted(unknown)}")
    if "type" in s:
        types = s["type"] if isinstance(s["type"], list) else [s["type"]]
        if not any(_is(inst, t) for t in types):
            yield f"{path}: {inst!r} is not of type {types}"
            return
    if "enum" in s and inst not in s["enum"]:
        yield f"{path}: {inst!r} is not one of {s['enum']}"
    if "const" in s and inst != s["const"]:
        yield f"{path}: {inst!r} is not {s['const']!r}"
    if isinstance(inst, str):
        if "pattern" in s and not re.search(s["pattern"], inst):
            yield f"{path}: {inst!r} does not match {s['pattern']}"
        if len(inst) < s.get("minLength", 0):
            yield f"{path}: {inst!r} is too short"
    if _is(inst, "number"):
        if "minimum" in s and inst < s["minimum"]:
            yield f"{path}: {inst} < {s['minimum']}"
        if "maximum" in s and inst > s["maximum"]:
            yield f"{path}: {inst} > {s['maximum']}"
    if isinstance(inst, list):
        if len(inst) < s.get("minItems", 0):
            yield f"{path}: fewer than {s['minItems']} items"
        if "items" in s:
            for i, x in enumerate(inst):
                yield from _check(x, s["items"], root, f"{path}[{i}]")
    if isinstance(inst, dict):
        for k in s.get("required", []):
            if k not in inst:
                yield f"{path}: {k!r} is required"
        if len(inst) < s.get("minProperties", 0):
            yield f"{path}: fewer than {s['minProperties']} properties"
        props = s.get("properties", {})
        extra = s.get("additionalProperties", True)
        for k, v in inst.items():
            if "propertyNames" in s:
                yield from _check(k, s["propertyNames"], root, f"{path}.{k}(name)")
            if k in props:
                yield from _check(v, props[k], root, f"{path}.{k}")
            elif extra is False:
                yield f"{path}: unknown property {k!r}"
            elif isinstance(extra, dict):
                yield from _check(v, extra, root, f"{path}.{k}")
        for k, needs in s.get("dependentRequired", {}).items():
            if k in inst:
                for n in needs:
                    if n not in inst:
                        yield f"{path}: {k!r} needs {n!r}"
    if "oneOf" in s:
        ok = [sub for sub in s["oneOf"] if not list(_check(inst, sub, root, path))]
        if len(ok) != 1:
            yield f"{path}: matches {len(ok)} of the oneOf schemas, not exactly one"
    if "not" in s and not list(_check(inst, s["not"], root, path)):
        yield f"{path}: matches a schema it must not match"
    if "if" in s:
        branch = "then" if not list(_check(inst, s["if"], root, path)) else "else"
        if branch in s:
            yield from _check(inst, s[branch], root, path)
