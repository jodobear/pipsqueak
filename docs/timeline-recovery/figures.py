"""Offline recovery evidence checks. Use --render to regenerate PNG."""
import argparse
import json
import math
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent
CASES = [f'{v}-{k}-{m}' for v in ['dense', 'sparse']
         for k, m in [('rust', 'native'), ('ts', 'js'), ('ts', 'wasm')]]


def require(value, message):
    if not value:
        raise ValueError(message)


def finite(value):
    require(type(value) in (int, float) and math.isfinite(value) and value >= 0, 'invalid number')
    return value


def load():
    return json.loads((HERE / 'samples.json').read_text())


def matrix(rows):
    expected = [(n, c) for n in [8192, 65536] for c in CASES]
    require([(r['N'], r['case']) for r in rows] == expected, 'missing, duplicate, wrong-size or misordered matrix')


def validate(data, provenance):
    for n in ['8192', '65536']:
        require(provenance['readerExitStatuses'][n] ==
                {'collector-time.log': 0, 'audit-time.log': 0, 'collector': 0, 'audit': 0}, 'nonzero or missing exit')
    matrix(data['pauses'])
    for r in data['pauses']:
        n = r['N']
        require(r['integrity'] is True and r['pressure']['pauseProven'] is True, 'integrity or pause missing')
        require(r['timingEligible'] is False and r['pairedTimingEligible'] is False, 'pressure is timing-ineligible')
        require(r['cutoffMisses'] == [f'burst-{i:02}' for i in range(9, 14)], 'wrong missed cutoffs')
        require(r['retained'] == n and r['accepted'] == [2*(n-129), n-129] and r['requests'] == 4, 'retention/counter mismatch')
        eligible = 383 if r['case'].startswith('dense') else 48
        require(r['eligible'] == eligible, 'wrong eligible denominator')
        for key in ['late', 'neverVisible']:
            require(type(r[key]) is int and r[key] >= 0, 'invalid visibility count')
        require(r['late'] + r['neverVisible'] <= eligible, 'combined late+omitted count exceeds eligible denominator')
        require(len(r['offerSlipMs']) == 24, 'missing offer slips')
        slip = max(finite(x) for x in r['offerSlipMs'])
        expected = {'slow reader, no timing comparison', 'cutoff miss', 'omitted/censored/late eligible IDs'}
        if slip > 5:
            expected.add('offer schedule compromised')
        require(set(r['exclusions']) == expected, 'lost timing exclusion')
        p = r['pressure']
        require(1000 <= finite(p['pauseMs']) <= 1200 and p['samples'] >= 10, 'invalid pause duration/samples')
        require(0 < p['maxUnreadPipeBytes'] <= p['pipeCapacityBytes'], 'invalid pipe bytes')
        require(type(p['pipeWriteSamples']) is int and 0 <= p['pipeWriteSamples'] <= p['samples'], 'invalid pipe-write samples')
        require(p['blockedClientProven'] is (p['pipeWriteSamples'] > 0), 'pipe-write flag mismatch')
    matrix(data['diagnostics'])
    for r in data['diagnostics']:
        n = r['N']
        total = 128 + 3*(n-512) + 1149 + 1
        require(r['diagnosticIntegrity'] is True and r['timingEligible'] is False and
                r['pairedTimingEligible'] is False, 'invalid diagnostic scope')
        require(r['observedOccurrences'] == r['expectedOccurrences'] == total and r['uniqueIDs'] == n,
                'verifier occurrence mismatch')
        require(r['cache'] == 128 and r['prefill'] == 3*(n-512), 'verification phase count mismatch')
        rust = '-rust-' in r['case']
        keys = ['verify_input', 'hash_attempt', 'hash_success', 'schnorr_attempt', 'schnorr_success', 'verify_success'] if rust else [
            'verify-entry', 'hash-enter', 'hash-return', 'schnorr-enter', 'schnorr-return', 'verify-return']
        require(all(r['counts'][k] == total for k in keys), 'missing actual verifier path')
        stats = r['foreground']
        expected_keys = {'admission', 'queue_wait_lower', 'queue_wait_upper', 'service'} if rust else {'batch_schedule_to_fire'}
        require(set(stats) == expected_keys, 'wrong foreground metric scope')
        for v in stats.values():
            require(v['samples'] == r['phase_samples']['foreground'] > 0, 'phase sample mismatch')
            require(finite(v['min_ns']) <= finite(v['p95_ns']) <= finite(v['max_ns']), 'invalid percentile')
        if rust:
            p = r['post_final_admission_measurement']
            require(p['available'] is True and p['foreground_statistics_available'] is True, 'foreground stats unavailable')
            require(all(stats['queue_wait_lower'][key] <= stats['queue_wait_upper'][key]
                        for key in ['min_ns', 'p95_ns', 'max_ns']), 'queue bounds reversed')
        else:
            require(r['post_final_admission_measurement'] is None and stats['batch_schedule_to_fire']['samples'] == 24,
                    'TS timer cannot become Rust queue statistic')
    cached = data['cachedPage']
    require([r['name'] for r in cached] == [f'paired1-{p}-{i}-rust' for p in ['js', 'wasm'] for i in [1, 2, 3]],
            'expected six measured Rust cache samples only')
    for r in cached:
        require(finite(r['cacheFirstMs']) > 0 and r['cacheObservedBeforeReq'] is True, 'invalid cached-page evidence')
    return data


def verify():
    data = validate(load(), json.loads((HERE / 'provenance.json').read_text()))
    print('12 pause cases, 12 diagnostic cases, 6 measured Rust cache samples verified.')
    cache = [r['cacheFirstMs'] for r in data['cachedPage']]
    print('Cached page ms min/median/max', min(cache), median(cache), max(cache))
    for r in data['pauses']:
        print(r['N'], r['case'], 'late', r['late'], 'never visible', r['neverVisible'], 'retained', r['retained'])
    return data


def render(data):
    import matplotlib
    matplotlib.use('Agg')
    import matplotlib.pyplot as plt
    plt.rcParams.update({'font.size': 12, 'font.family': 'DejaVu Sans', 'figure.facecolor': 'white',
                         'axes.facecolor': 'white', 'savefig.facecolor': 'white',
                         'axes.spines.top': False, 'axes.spines.right': False})
    fig = plt.figure(figsize=(9, 8.5), dpi=200)
    grid = fig.add_gridspec(2, 2, width_ratios=[5, 1], hspace=.5, wspace=.12)
    for panel, n in enumerate([8192, 65536]):
        ax = fig.add_subplot(grid[panel, 0]); stored = fig.add_subplot(grid[panel, 1], sharey=ax)
        rows = [r for r in data['pauses'] if r['N'] == n]
        for i, r in enumerate(rows):
            ax.barh(i, r['late'], color='#D55E00', label='Late, then visible' if i == 0 else None, height=.6)
            ax.barh(i, r['neverVisible'], left=r['late'], color='#6F4C9B', hatch='//',
                    label='Never visible' if i == 0 else None, height=.6)
            ax.text(r['late']+r['neverVisible']+1.5, i,
                    f"{r['late']} / {r['neverVisible']}", va='center', fontsize=11)
            stored.text(1, i, f"{r['retained']:,}", transform=stored.get_yaxis_transform(), ha='right', va='center')
        labels = [r['case'].replace('dense-', 'Dense / ').replace('sparse-', 'Sparse / ').replace('rust-native', 'Rust').replace('ts-js', 'TS JS').replace('ts-wasm', 'TS WASM') for r in rows]
        ax.set_yticks(range(6), labels);ax.invert_yaxis();ax.set_xlim(0,108);ax.set_xticks([0,20,40,60,80,100])
        ax.set_xlabel('Eligible foreground IDs · labels show late / never visible')
        ax.set_title(f'{n:,} retained events', loc='left', fontsize=14, weight='bold')
        ax.grid(axis='x', alpha=.15);ax.set_axisbelow(True)
        stored.set_axis_off();stored.text(1, 1.02, 'Stored total', transform=stored.transAxes, ha='right', fontsize=11)
    fig.suptitle('One-second output pause', x=.06, ha='left', fontsize=19, weight='bold', y=.98)
    handles, labels = ax.get_legend_handles_labels()
    fig.legend(handles, labels, loc='upper left', bbox_to_anchor=(.05,.95), ncol=2, frameon=False)
    fig.text(.06,.027,'Dense denominator 383 IDs. Sparse denominator 48. All signed rows retained.\nSnapshot gaps persist despite stable final page. Untimed cases, no speed comparison.', fontsize=10)
    fig.subplots_adjust(left=.26,right=.97,top=.85,bottom=.14)
    fig.savefig(HERE/'output-pause.png',dpi=200);plt.close(fig)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--render', action='store_true')
    args = parser.parse_args()
    data = verify()
    if args.render:
        render(data)
