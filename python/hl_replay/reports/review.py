"""Review local fills against a matching tape."""
from ..execution import review


def run(replay, **options):
    return review(replay=replay, **options)
