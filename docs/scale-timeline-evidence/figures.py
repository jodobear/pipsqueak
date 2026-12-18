"""Validate scale sample arithmetic. Use --render for tracked PNG charts."""
import argparse
import json
import math
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent


def require(condition, message):
    if not condition:
        raise ValueError(message)


def number(value, positive=False):
    require(type(value) in (int, float) and math.isfinite(value), 'nonfinite number')
    require(value > 0 if positive else value >= 0, 'number outside allowed range')
    return value


def load():
    return json.loads((HERE / 'samples.json').read_text())


def plan(n):
    result = []
    for view in ['dense', 'sparse']:
        for partner in ['js', 'wasm']:
            for repeat in range(4):
                order = ['rust', 'ts'] if repeat in (0, 1, 3) else ['ts', 'rust']
                if partner == 'wasm':
                    order.reverse()
                phase = 'warmup' if repeat == 0 else f'pair-{repeat}'
                parent = f'{view}/{partner}/' + ('warmup' if repeat == 0 else f'pair-{repeat}')
                for side, kind in enumerate(order):
                    mode = 'native' if kind == 'rust' else partner
                    result.append(dict(index=len(result), N=n, view=view, partner=partner,
                                       repeat=repeat, phase=phase, side=side, kind=kind, mode=mode,
                                       parent=parent, case=f'{view}-{kind}-{mode}'))
    return result


def spread(values):
    return median(values), min(values), max(values)


def validate(data):
    require(isinstance(data, list) and [x['N'] for x in data] == [8192, 65536],
            'expected ordered sizes 8192, 65536 exactly once')
    groups = []
    previous = None
    for campaign in data:
        n = campaign['N']
        require(type(n) is int, 'size must be integer')
        runs = campaign['runs']
        require(isinstance(runs, list) and len(runs) == 32, 'expected 32 ordered runs per size')
        for expected, r in zip(plan(n), runs):
            require(r['spec'] == expected, 'run spec missing, duplicated, misordered or wrong size')
            require(type(r['N']) is int and r['N'] == n and r['retained'] == n, 'run size mismatch')
            start, end, teardown = [number(r[k]) for k in ['start', 'exit', 'teardown']]
            require(start < end <= teardown and (previous is None or previous < start), 'run chronology mismatch')
            previous = teardown
            lat = r['latencyMs']
            count = 383 if expected['view'] == 'dense' else 48
            require(len(lat) == count and type(r['eligibleCount']) is int and r['eligibleCount'] == count,
                    'wrong eligible latency count')
            for value in lat:
                number(value)
            require(max(lat) <= 200, 'late eligible latency')
            require(sorted(lat)[math.ceil(.95 * count)-1] == number(r['p95Ms'], True), 'p95 mismatch')
            require(r['exclusions'] == [], 'excluded run in eligible release')
            require(len(r['offerSlipMs']) == 24 and max(number(v) for v in r['offerSlipMs']) <= 5,
                    'offer schedule mismatch')
            require(r['foregroundDeliveries'] == 1149 and r['requests'] == 4, 'delivery/request count mismatch')
            require(r['accepted'] == [(n-129)*2, n-129], 'accepted counter mismatch')
            require(math.isclose(1149000 / number(r['pacedWindowMs'], True), number(r['pacedRate'], True),
                                 rel_tol=1e-12), 'paced rate mismatch')
            for key in ['VmHWMBytes', 'stdoutBytes', 'outputRecords', 'prefillMs']:
                number(r[key], True)
        for view in ['dense', 'sparse']:
            for partner in ['js', 'wasm']:
                pairs = []
                for repeat in [1, 2, 3]:
                    pair = {r['spec']['kind']: r for r in runs if r['spec']['view'] == view and
                            r['spec']['partner'] == partner and r['spec']['repeat'] == repeat}
                    require(set(pair) == {'rust', 'ts'}, 'pair needs both runtimes')
                    pairs.append(pair)
                ratios = [p['ts']['p95Ms'] / p['rust']['p95Ms'] for p in pairs]
                rates = [p['rust']['pacedRate'] / p['ts']['pacedRate'] for p in pairs]
                groups.append(dict(N=n, view=view, partner=partner, pairs=pairs, ratios=ratios, rates=rates))
    return groups


def verify(data=None):
    data = load() if data is None else data
    groups = validate(data)
    for n in [8192, 65536]:
        selected = [g for g in groups if g['N'] == n]
        ratios = [v for g in selected for v in g['ratios']]
        rates = [v for g in selected for v in g['rates']]
        print(n, 'eligible pairs', len(ratios), 'p95 hits/misses', sum(v >= 100 for v in ratios),
              sum(v < 100 for v in ratios), 'paced hits/misses', sum(v >= 100 for v in rates), sum(v < 100 for v in rates))
        for g in selected:
            print(g['view'], g['partner'], 'p95 ratio median/min/max', spread(g['ratios']),
                  'rate ratio', spread(g['rates']))
            for rt in ['rust', 'ts']:
                print(rt, {k: spread([p[rt][k] for p in g['pairs']])
                           for k in ['p95Ms', 'VmHWMBytes', 'pacedRate', 'requests']})
    print(sum(len(c['runs']) for c in data), 'runs verified, warmups excluded from ratios')
    return groups


def render(groups):
    import matplotlib
    matplotlib.use('Agg')
    import matplotlib.pyplot as plt
    plt.rcParams.update({'font.size': 12, 'font.family': 'DejaVu Sans', 'figure.facecolor': 'white',
                         'axes.facecolor': 'white', 'savefig.facecolor': 'white',
                         'axes.spines.top': False, 'axes.spines.right': False})
    blue, orange = '#0072B2', '#D55E00'
    for n in [8192, 65536]:
        rows = [g for g in groups if g['N'] == n]
        fig = plt.figure(figsize=(9, 8), dpi=200)
        grid = fig.add_gridspec(2, 2, width_ratios=[5, 1], wspace=.14)
        ratio = fig.add_subplot(grid[0, 0])
        medians = fig.add_subplot(grid[0, 1], sharey=ratio)
        absolute = fig.add_subplot(grid[1, :])
        medians.set_axis_off()
        medians.text(1, 1.04, 'Median', transform=medians.transAxes, ha='right', fontsize=12)
        labels = [g['view'].title() + ' / ' + ('JS' if g['partner'] == 'js' else 'full-WASM') for g in rows]
        for idx, g in enumerate(rows):
            mid, lo, hi = spread(g['ratios'])
            ratio.errorbar(mid, idx, xerr=[[mid-lo], [hi-mid]], fmt='o', color=blue, capsize=5, lw=2)
            medians.text(1, idx, f'{mid:.2f}x', transform=medians.get_yaxis_transform(),
                         va='center', ha='right', fontsize=12)
            for rt, off, color, marker in [('rust', -.15, blue, 'o'), ('ts', .15, orange, 's')]:
                mid, lo, hi = spread([p[rt]['p95Ms'] for p in g['pairs']])
                absolute.errorbar(mid, idx+off, xerr=[[mid-lo], [hi-mid]], fmt=marker,
                                  color=color, capsize=4, lw=2, label=rt.upper() if idx == 0 else None)
                absolute.annotate(f'{mid:.2f}', (mid, idx+off), xytext=(7, 6), textcoords='offset points', fontsize=11)
        ratio.axvline(100, color='#666666', ls='--', lw=1)
        ratio.set_xlim(0,110);ratio.set_xticks([0,25,50,75,100]);ratio.set_xlabel('Paired TS / Rust p95 ratio · 100x target dashed')
        absolute.set_xlim(0,43);absolute.set_xticks([0,10,20,30,40]);absolute.set_xlabel('External p95 (ms) · lower is faster')
        for ax in [ratio, absolute]:
            ax.set_yticks(range(4), labels);ax.invert_yaxis();ax.grid(axis='x', alpha=.18);ax.set_axisbelow(True)
        absolute.legend(loc='upper center', bbox_to_anchor=(.58, 1.19), frameon=False, ncol=2)
        hits=sum(v >= 100 for g in rows for v in g['ratios'])
        fig.suptitle(f'{n:,}-event SDK adapters', x=.06, ha='left', fontsize=19, weight='bold', y=.98)
        fig.text(.06,.927,f'Median and observed range of 3 pairs/group. {hits}/12 reach 100x p95.', fontsize=12)
        fig.text(.06,.025,'Paced foreground with native output and batching. One throttled host.\nEligible foreground IDs per run: 383 dense / 48 sparse.',fontsize=10)
        fig.subplots_adjust(left=.28,right=.97,top=.865,bottom=.13,hspace=.45)
        fig.savefig(HERE/f'p95-{n}.png',dpi=200);plt.close(fig)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--render', action='store_true')
    args = parser.parse_args()
    groups = verify()
    if args.render:
        render(groups)
