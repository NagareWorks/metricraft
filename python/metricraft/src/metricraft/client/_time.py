"""Timestamp units at the query and Prometheus exposition boundaries."""
from datetime import datetime, timezone
from decimal import ROUND_HALF_UP, Context, Decimal, InvalidOperation, Overflow, localcontext
from math import modf
import re
from typing import Optional, Tuple
import time

from metricraft.models import TimeValue

# Unix timestamps must not inherit rounding or traps from application arithmetic.
_TIME_CONTEXT = Context(prec=34, rounding=ROUND_HALF_UP, Emin=-999999, Emax=999999,
                        clamp=0, traps=[InvalidOperation, Overflow])


def _numeric_seconds(value) -> Decimal:
    number = Decimal(str(value))
    if not number.is_finite():
        raise ValueError("Timestamp must be finite")
    return number / 1000 if abs(number) > Decimal("1e10") else number


def _format_seconds(number: Decimal, vm: bool) -> str:
    if vm:
        # VictoriaMetrics interprets negatives as relative times and rescales
        # large epochs. Keep numeric seconds within its absolute time range.
        if not 0 <= number <= Decimal("9223372036.854"):
            raise ValueError("Timestamp outside VictoriaMetrics Unix seconds range")
    text = str(int(number)) if number == number.to_integral_value() else format(number, "f")
    # VM tries a calendar year before a timestamp for any four characters.
    if vm and len(text) == 4:
        return text + ("0" if "." in text else ".0")
    return text


def query_time(value: TimeValue, *, vm: bool) -> Optional[str]:
    if value is None or isinstance(value, str):
        return value
    if isinstance(value, datetime):
        number = Decimal(str(value.timestamp()))
    elif isinstance(value, (int, float)) and not isinstance(value, bool):
        with localcontext(_TIME_CONTEXT):
            number = _numeric_seconds(value)
    else:
        raise ValueError("Unsupported time format: " + str(type(value)))
    return _format_seconds(number, vm)


def ingestion_milliseconds(value: TimeValue) -> int:
    """Accept epoch seconds/milliseconds or absolute ISO timestamps; emit milliseconds."""
    if isinstance(value, str):
        try:
            seconds = _numeric_seconds(value)
        except InvalidOperation:
            try:
                parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
            except ValueError as exc:
                raise ValueError("Ingestion requires an absolute timestamp") from exc
            seconds = Decimal(str(parsed.timestamp()))
    elif isinstance(value, datetime):
        seconds = Decimal(str(value.timestamp()))
    elif isinstance(value, (int, float)) and not isinstance(value, bool):
        seconds = _numeric_seconds(value)
    else:
        raise ValueError("Ingestion requires an absolute timestamp")
    return int(seconds * 1000)


def _vm_milliseconds(nanos: int) -> int:
    # VictoriaMetrics timeutil.ParseTimeMsec rounds after conversion to float64.
    if not 0 <= nanos < 2**63:
        raise ValueError("Timestamp outside VictoriaMetrics Unix seconds range")
    rounded = Decimal.from_float(nanos / 1e6).to_integral_value(rounding=ROUND_HALF_UP)
    return min(int(rounded), (2**63 - 1) // 1_000_000)


def _end_milliseconds(text: str, vm: bool) -> int:
    """Use the server's evaluation grid before subtracting the default hour."""
    ambiguous = "Provide start explicitly for a relative or ambiguous end"
    try:
        number = Decimal(text)
    except InvalidOperation:
        # Keep nanoseconds separately. Python 3.8 only accepts 3 or 6 decimal places.
        fraction = re.search(r"(?<=\d\d:\d\d:\d\d)[.,](\d+)", text)
        iso = text[:fraction.start()] + text[fraction.end():] if fraction else text
        if vm:
            # VM accepts explicitly zoned dates. Python reads the offset as a clock.
            iso = re.sub(r"^(\d{4}-\d\d-\d\d)(Z|[+-]\d\d:\d\d)$", r"\1T00:00:00\2", iso)
        try:
            parsed = datetime.fromisoformat(iso.replace("Z", "+00:00"))
        except ValueError as exc:
            raise ValueError(ambiguous) from exc
        if vm and parsed.tzinfo is None:
            raise ValueError(ambiguous)
        nanos = int(fraction[1][:9].ljust(9, "0")) if fraction else 0
        delta = parsed.astimezone(timezone.utc) - datetime(1970, 1, 1, tzinfo=timezone.utc)
        seconds = delta.days * 86400 + delta.seconds
        total = seconds * 1_000_000_000 + nanos
        if vm:
            return _vm_milliseconds(total)
        # Prometheus evaluates signed Unix nanoseconds truncated toward zero.
        return int(Decimal(total) / 1_000_000)
    if not number.is_finite() or number.copy_abs() >= 2**63:
        raise ValueError(ambiguous)
    if vm:
        if text.startswith("-") or len(text) == 4:
            raise ValueError(ambiguous)
        # VM selects seconds, ms, us or ns by the capacity of int64 nanoseconds.
        for nanos_per_unit in (1_000_000_000, 1_000_000, 1_000, 1):
            if int(number) <= (2**63 - 1) // nanos_per_unit:
                return _vm_milliseconds(int(number * nanos_per_unit))
        raise ValueError(ambiguous)
    # Prometheus web/api/v1.parseTime splits the float64 before rounding.
    fraction_seconds, whole = modf(float(number))
    millis = Decimal.from_float(fraction_seconds * 1000).to_integral_value(rounding=ROUND_HALF_UP)
    return int(whole) * 1000 + int(millis)


def range_bounds(start: TimeValue, end: TimeValue, *, vm: bool) -> Tuple[str, str]:
    """Compute the default hour in seconds without applying the input unit heuristic twice."""
    until = query_time(int(time.time()) if end is None else end, vm=vm)
    assert until is not None
    if start is None:
        with localcontext(_TIME_CONTEXT) as context:
            # Scale every supplied digit before VM truncates fractional nanoseconds.
            context.prec = max(context.prec, len(until) + 9)
            start_seconds = Decimal(_end_milliseconds(until, vm) - 3600000) / 1000
            return _format_seconds(start_seconds, vm), until
    first = query_time(start, vm=vm)
    assert first is not None
    return first, until
