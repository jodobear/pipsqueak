"""Check the retained summaries and print every measured release pair."""
import argparse
import itertools
import json
import math
import string
from pathlib import Path


SIZES = {
    "release": (512, 8192),
    "diagnostic": (512, 8192, 65536),
    "confirmation": (512, 8192),
    "pressure": (512, 8192, 65536),
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def positive(value):
    return type(value) in (int, float) and math.isfinite(value) and value > 0


def cases(family, size):
    for view in ('dense', 'sparse'):
        if family == 'pressure':
            if size != 65536 or view == 'dense':
                for runtime in ('rust',) if size == 65536 else ('rust', 'js', 'wasm'):
                    yield (family, size, view, None, runtime)
        else:
            for ts, order in [('js', ('rust', 'js')), ('wasm', ('wasm', 'rust'))]:
                if family == 'confirmation':
                    order = tuple(reversed(order))
                for runtime in order:
                    yield (family, size, view, ts, runtime)


def check_row(row):
    size = row['retained']
    family = row['family']
    require(row['requests'] == 4, 'request count')
    require(row['accepted'] == [2 * (size - 129), size - 129], 'accepted counts')
    require(positive(row['peakBytes']), 'peak memory')
    digest = row['auditSHA256']
    require(len(digest) == 64 and all(c in string.hexdigits.lower() for c in digest), 'audit digest')
    require(len(row['offerSlipMs']) == 24, 'offer schedule length')
    require(all(math.isfinite(x) and x >= 0 for x in row['offerSlipMs']), 'offer slips')
    require(all(1 <= v <= 24 for v in row['missedCutoffs'] + row['crossedCutoffs']), 'cutoff indexes')
    late, omitted = row['late'], row['omitted']
    limit = 383 if row['view'] == 'dense' else 48
    require(
        type(late) is int and type(omitted) is int and late >= 0 and omitted >= 0
        and late + omitted <= limit,
        'delivery counts',
    )
    visible_p95 = row['visibleP95Ms']
    require(visible_p95 is None if omitted else positive(visible_p95), 'visibility censor')
    require(positive(row['pacedWindowMs']), 'paced interval')
    require(math.isclose(row['pacedDeliveriesPerSecond'], 1_149_000/row['pacedWindowMs']), 'paced rate')
    reasons = ['slow reader, no timing comparison'] if family == 'pressure' else []
    if row['missedCutoffs']:
        reasons.append('cutoff miss')
    if max(row['offerSlipMs']) > 5 or row['crossedCutoffs']:
        reasons.append('offer schedule compromised')
    if late or omitted:
        reasons.append('omitted/censored/late eligible IDs')
    require(row['exclusions'] == reasons and row['eligible'] is (not reasons), 'eligibility mismatch')
    if family == 'pressure':
        pause = row['pause']
        require(1000 <= pause['durationMs'] <= 1200 and pause['samples'] >= 10, 'pause witness')
        require(pause['unreadBytes'] > 0 and 0 <= pause['pipeWriteSamples'] <= pause['samples'], 'pipe evidence')
    if family in ('diagnostic', 'confirmation'):
        phases = row['phases']
        expected = dict(cache=128, profile=1, foreground=1149)
        if size > 512:
            expected['prefill'] = 3 * (size - 512)
        require({name:v['count'] for name,v in phases.items()} == expected, 'verification phases')
        require(row['verified'] == sum(expected.values()), 'verification total')
        for name,phase in phases.items():
            require(positive(phase['verificationP95Ms']), 'verification duration')
            if name != 'cache':
                require(positive(phase['windowMs']) and positive(phase['offerToVerifyP95Ms']), 'verification clocks')
                require(math.isclose(phase['verifiedPerSecond'], 1000 * phase['count']/phase['windowMs']), 'verified rate')


def pairs(rows, family):
    selected = [row for row in rows if row['family'] == family]
    for key, group in itertools.groupby(
        selected, key=lambda row: (row['retained'], row['view'], row['partner'])
    ):
        yield key, sorted(group, key=lambda row: row['runtime'] != 'rust')


def eligible(pair):
    return all(row['eligible'] for row in pair)


def ratios(pair):
    rust, ts = pair
    return (
        ts['visibleP95Ms'] / rust['visibleP95Ms'],
        rust['pacedDeliveriesPerSecond'] / ts['pacedDeliveriesPerSecond'],
    )


def gate(pair):
    causes = []
    for side, row in zip(('Rust', 'TS'), pair):
        missed = len(row['missedCutoffs'])
        if missed:
            causes.append(f'{side} {missed} cutoff ' + ('miss' if missed == 1 else 'misses'))
        if row['late'] or row['omitted']:
            causes.append(f'{side} {row["late"]} late, {row["omitted"]} omitted')
        slip = max(row['offerSlipMs'])
        if slip > 5:
            causes.append(f'{side} offer slip {slip:.3f} ms')
        crossed = len(row['crossedCutoffs'])
        if crossed:
            causes.append(f'{side} {crossed} burst ' + ('crossing' if crossed == 1 else 'crossings'))
    return ', '.join(causes) or 'passed'


def format_pair(values, digits=2, missing='censored'):
    return ' / '.join(missing if value is None else f'{value:,.{digits}f}' for value in values)


def table(rows, family):
    if family == 'pressure':
        lines = [
            '| Retained | View | Rust late / omitted | JS late / omitted | Full-WASM late / omitted |',
            '|---:|---|---:|---:|---:|',
        ]
        for (size, view, _), group in pairs(rows, family):
            values = {row['runtime']: f'{row["late"]} / {row["omitted"]}' for row in group}
            cells = [values.get(runtime, 'earlier pin') for runtime in ('rust', 'js', 'wasm')]
            lines.append(f'| {size:,} | {view} | ' + ' | '.join(cells) + ' |')
        return '\n'.join(lines)

    if family == 'release':
        lines = [
            '| Retained | View | TS verifier | Visible p95 ms | Paced deliveries/s | Peak bytes | p95 / rate ratio or exclusion |',
            '|---:|---|---|---:|---:|---:|---|',
        ]
    else:
        lines = [
            '| Retained | View | TS verifier | Visible p95 ms | Offer delay p95 ms | Foreground verified/s | Prefill verified/s | Peak bytes | REQs and checks each | Delivery and schedule gate |',
            '|---:|---|---|---:|---:|---:|---:|---:|---|---|',
        ]
    for (size, view, ts), pair in pairs(rows, family):
        verifier = 'JS' if ts == 'js' else 'full-WASM'
        p95 = format_pair(row['visibleP95Ms'] for row in pair)
        peak = format_pair((row['peakBytes'] for row in pair), 0)
        cells = [f'{size:,}', view, verifier, p95]
        reason = gate(pair)
        if family == 'release':
            rate = format_pair((row['pacedDeliveriesPerSecond'] for row in pair), 1)
            if eligible(pair):
                p95_ratio, rate_ratio = ratios(pair)
                reason = f'{p95_ratio:.2f}× / {rate_ratio:.3f}×'
            cells += [rate, peak, reason]
        else:
            foreground = [row['phases']['foreground'] for row in pair]
            delay = format_pair(phase['offerToVerifyP95Ms'] for phase in foreground)
            rate = format_pair((phase['verifiedPerSecond'] for phase in foreground), 1)
            prefill = format_pair(
                (row['phases'].get('prefill', {}).get('verifiedPerSecond') for row in pair), 1, '—'
            )
            work = f'{pair[0]["requests"]} / {pair[0]["verified"]:,}'
            cells += [delay, rate, prefill, peak, work, reason]
        lines.append('| ' + ' | '.join(cells) + ' |')
    return '\n'.join(lines)


def coverage(rows, family):
    return {key for key, pair in pairs(rows, family) if eligible(pair)}


def coverage_text(rows):
    initial = coverage(rows, 'diagnostic')
    confirmation = coverage(rows, 'confirmation')
    combined = initial | confirmation
    primary = {key for key, _ in pairs(rows, 'diagnostic')}
    required_confirmation = {key for key, _ in pairs(rows, 'confirmation')}
    missing = sorted(primary - combined)
    text = (f'Initial diagnostic gates passed for {len(initial)}/{len(primary)} pairs. '
            f'Confirmation gates passed for {len(confirmation)}/{len(required_confirmation)} pairs.\n'
            f'At least one pair passed for {len(combined)}/{len(primary)} workload keys.')
    if missing:
        text += ' Missing keys are ' + ', '.join(f'{size:,} {view} {ts}' for size, view, ts in missing) + '.'
    return text


def main():
    parser = argparse.ArgumentParser()
    output = parser.add_mutually_exclusive_group()
    output.add_argument('--table', choices=SIZES)
    output.add_argument('--coverage', action='store_true')
    args = parser.parse_args()
    path = Path(__file__)
    rows = json.loads(path.with_name('samples.json').read_text())['rows']
    expected = [key for family, sizes in SIZES.items() for size in sizes for key in cases(family, size)]
    actual = [(r['family'],r['retained'],r['view'],r['partner'],r['runtime']) for r in rows]
    require(actual == expected, 'missing, repeated or misordered case')
    for row in rows:
        check_row(row)
    if args.table:
        print(table(rows, args.table))
        return
    if args.coverage:
        print(coverage_text(rows))
        return

    report = (path.parent.parent / 'live-cost-replay.md').read_text()
    for family in SIZES:
        require(report.count(table(rows, family)) == 1, f'{family} report table drift')
    require(report.count(coverage_text(rows)) == 1, 'diagnostic coverage summary drift')
    matched = excluded = p95_hits = rate_hits = 0
    for key, pair in pairs(rows, 'release'):
        label = ' '.join(map(str, key))
        if eligible(pair):
            p95_ratio, rate_ratio = ratios(pair)
            p95_hits += p95_ratio >= 100
            rate_hits += rate_ratio >= 100
            matched += 1
            print(f'{label} p95 {p95_ratio:.4f}x rate {rate_ratio:.4f}x')
        else:
            excluded += 1
            print(f'{label} excluded {gate(pair)}')
    for family in ('diagnostic', 'confirmation'):
        print(f'{family} eligible {sorted(coverage(rows, family))}')
    primary = {key for key, _ in pairs(rows, 'diagnostic')}
    combined = coverage(rows, 'diagnostic') | coverage(rows, 'confirmation')
    print(f'Diagnostic workload coverage {len(combined)}/{len(primary)}')
    print(f'Eligible keys {sorted(combined)}')
    print(f'Missing keys {sorted(primary - combined)}')
    print(f'{len(rows)} cases, {matched} eligible release pairs, {excluded} excluded, '
          f'{p95_hits} p95 hits and {rate_hits} rate hits at 100x')


if __name__ == '__main__':
    main()
