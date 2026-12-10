#!/usr/bin/env python3
"""JSON (as in examples/*.json) -> Candid text argument for dfx.

Mapping: object -> record, array -> vec, number -> nat literal, string -> text,
a one-key object whose key starts with an upper-case letter -> variant (e.g. {"Fixed": 5}).
dfx type-checks the result against fusion_agent.did, so a wrong shape is refused before the call.
usage: tools/json2candid.py examples/rules.json   -> prints "(record { ... })"
"""
import json, sys

def c(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v)
    if isinstance(v, list):
        return "vec { " + "; ".join(c(x) for x in v) + " }"
    if isinstance(v, dict):
        if len(v) == 1 and next(iter(v))[:1].isupper():
            k, x = next(iter(v.items()))
            return f"variant {{ {k} = {c(x)} }}" if x is not None else f"variant {{ {k} }}"
        return "record { " + "; ".join(f"{k} = {c(x)}" for k, x in v.items()) + " }"
    if v is None:
        return "null"
    raise SystemExit(f"unsupported JSON value: {v!r}")

if __name__ == "__main__":
    print("(" + c(json.load(open(sys.argv[1]))) + ")")
