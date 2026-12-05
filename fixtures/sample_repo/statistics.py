def arithmetic_mean(values: list[float]) -> float:
    """Return the arithmetic mean of a nonempty list."""
    return sum(values) / len(values)


def median_value(values: list[float]) -> float:
    """Return the middle value or the mean of the two middle values."""
    ordered = sorted(values)
    midpoint = len(ordered) // 2
    return (ordered[midpoint - 1] + ordered[midpoint]) / 2 if len(ordered) % 2 == 0 else ordered[midpoint]


def sample_variance(values: list[float]) -> float:
    """Use Bessel's correction to estimate variance."""
    mean = arithmetic_mean(values)
    return sum((value - mean) ** 2 for value in values) / (len(values) - 1)


def min_max_span(values: list[float]) -> float:
    """Return the difference between the extrema."""
    return max(values) - min(values)


def root_mean_square(values: list[float]) -> float:
    """Return the square root of the mean of the squared values."""
    return arithmetic_mean([value ** 2 for value in values]) ** 0.5
