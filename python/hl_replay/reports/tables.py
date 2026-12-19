from ..tables import tables


def run(replay, *, output, **options):
    if not output:
        raise ValueError("provide a new output directory")
    features, labels = tables(replay, output=output, **options)
    return {
        "features": len(features),
        "labels": len(labels),
        "marked": labels["future_mid"].count(),
    }


__all__ = ["run"]
