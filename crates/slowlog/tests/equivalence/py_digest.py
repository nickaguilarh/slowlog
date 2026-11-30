"""Ejecuta la versión Python de referencia y vuelca el resultado por clase en JSON.

Uso: python3 -I py_digest.py RUTA_REFERENCIA ARCHIVO_LOG[:ARCHIVO_LOG...] SALIDA.json

Los archivos pueden ser planos o .gz.

RUTA_REFERENCIA es el directorio que contiene los .py de la versión de referencia
(parser.py, fingerprint.py, stats.py). Se cargan como paquete sin ejecutar su __init__
para no requerir `rich`.
"""

import gzip
import importlib
import json
import sys
import types


def main() -> None:
    ref, log, out = sys.argv[1:4]
    pkg = types.ModuleType("slowref")
    pkg.__path__ = [ref]
    sys.modules["slowref"] = pkg
    parser = importlib.import_module("slowref.parser")
    stats = importlib.import_module("slowref.stats")

    digest = stats.Digest()
    always_write_time = 0.5
    for path in log.split(":"):
        opener = gzip.open if path.endswith(".gz") else open
        with opener(path, "rt", encoding="utf-8", errors="replace") as handle:
            for event in parser.parse_events(handle):
                limit = event.rate_limit
                if limit > 1 and event.metrics.get("Query_time", 0.0) < always_write_time:
                    event.weight = int(limit)
                if event.rate_limit > 1:
                    digest.rate_limits.add(event.rate_limit)
                digest.add(event)

    def metric_dict(metrics):
        return {
            name: {"sum": m.total, "min": m.minimum, "max": m.maximum, "avg": m.mean, "p95": m.p95,
                   "stddev": m.stddev, "median": m.median, "count": m.count}
            for name, m in metrics.items()
        }

    result = {
        "total": digest.total,
        "unique": len(digest.classes),
        "overall": metric_dict(digest.overall.metrics),
        "classes": [
            {"id": item.id, "label": item.label, "fingerprint": item.fingerprint, "count": item.count,
             "logged": item.sampled, "metrics": metric_dict(item.metrics), "users": dict(item.users),
             "hosts": dict(item.hosts), "dbs": dict(item.dbs), "flags": dict(item.flags),
             "sample": item.sample.sql if item.sample else None}
            for item in digest.classes.values()
        ],
    }
    with open(out, "w", encoding="utf-8") as handle:
        json.dump(result, handle)


main()
