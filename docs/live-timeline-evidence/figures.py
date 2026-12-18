"""Verify committed arithmetic; optionally render PNGs. No benchmark execution."""
import argparse
import json
import math
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent

def load(name):
    return json.loads((HERE / name).read_text())

def spread(values):
    return median(values), min(values), max(values)

def require(condition, message):
    if not condition:
        raise ValueError(message)


def number(value, label, positive=False):
    require(type(value) in (int, float) and math.isfinite(value), f'{label} must be finite')
    require(value > 0 if positive else value >= 0, f'{label} outside allowed range')
    return value


def verify(pairs=None, observations=None, reads=None):
    pairs = load('sdk-pairs.json') if pairs is None else pairs
    observations = load('sdk-observations.json') if observations is None else observations
    reads = load('rust-read-batches.json') if reads is None else reads
    expected_pairs = {(v, t, i) for v in ('dense', 'sparse')
                      for t in ('js', 'wasm') for i in (1, 2, 3)}
    require(isinstance(pairs, list) and len(pairs) == len(expected_pairs), 'expected 12 SDK pairs')
    keys = [(p['view'], p['partner'], p['index']) for p in pairs]
    require(all(type(p['index']) is int for p in pairs) and set(keys) == expected_pairs,
            'SDK pair identities must match exact view/partner/index set')
    expected_observations = {f'{v}/{t}/{i}/{rt}' for v, t, i in expected_pairs
                             for rt in ('rust', 'ts')}
    require(isinstance(observations, dict) and set(observations) == expected_observations,
            'observation keys must match all 24 SDK runs')
    p95_hits = rate_hits = timestamp_count = 0
    for p in pairs:
        require(set(p['runs']) == {'rust', 'ts'}, 'each SDK pair needs both runtimes')
        expected_order = ['rust', 'ts'] if p['index'] % 2 else ['ts', 'rust']
        if p['partner'] == 'wasm':
            expected_order.reverse()
        require(p['order'] == expected_order, 'SDK pair order mismatch')
        for rt, r in p['runs'].items():
            key = f"{p['view']}/{p['partner']}/{p['index']}/{rt}"
            samples = observations[key]
            count = 383 if p['view'] == 'dense' else 48
            require(isinstance(samples, list) and len(samples) == count and type(r['eligible']) is int and r['eligible'] == count,
                    f'{key} needs all {count} eligible observations')
            lat = []
            for sample in samples:
                require(isinstance(sample, list) and len(sample) == 2, 'timestamp pair shape mismatch')
                send, obs = sample
                number(send, 'send timestamp')
                number(obs, 'observation timestamp')
                lat.append(number(obs - send, 'latency'))
            timestamp_count += len(lat)
            lat.sort()
            require(lat[math.ceil(.95 * len(lat)) - 1] == number(r['p95Ms'], 'p95', positive=True),
                    f'{key} p95 mismatch')
            window = number(r['pacedWindowMs'], 'paced window', positive=True)
            require(math.isclose(1149000 / window, number(r['pacedRate'], 'paced rate', positive=True)),
                    f'{key} paced rate mismatch')
        p95_ratio = p['runs']['ts']['p95Ms'] / p['runs']['rust']['p95Ms']
        rate_ratio = p['runs']['rust']['pacedRate'] / p['runs']['ts']['pacedRate']
        require(number(p['p95Ratio'], 'p95 ratio') == p95_ratio, 'p95 ratio mismatch')
        require(number(p['rateRatio'], 'rate ratio') == rate_ratio, 'paced rate ratio mismatch')
        p95_hits += p95_ratio >= 100
        rate_hits += rate_ratio >= 100
    expected_sizes = {512, 8192, 65536}
    require(isinstance(reads, list) and len(reads) == len(expected_sizes), 'expected three Rust read sizes')
    require(all(type(r['N']) is int for r in reads) and {r['N'] for r in reads} == expected_sizes,
            'Rust read sizes must be 512, 8192, 65536 exactly once')
    batch_count = 0
    for size in reads:
        require(set(size['phases']) == {'prefill', 'final'}, 'Rust read phases must be prefill and final')
        for phase, p in size['phases'].items():
            raw = p['raw']
            require(isinstance(raw, list) and len(raw) == 7, 'expected seven read batches per phase')
            require(all(type(x['pair']) is int for x in raw) and {x['pair'] for x in raw} == set(range(7)),
                    'read batch indices must be 0..6 exactly once')
            ratios = []
            for x in raw:
                require(type(x['rounds']) is int and x['rounds'] == 300, 'expected 300 rounds per read batch')
                require(x['first'] == ('author' if x['pair'] % 2 == 0 else 'global'), 'read batch order mismatch')
                ratios.append(number(x['global_ns'], 'global ns', positive=True) /
                              number(x['author_ns'], 'author ns', positive=True))
            require(median(ratios) == number(p['medianRatio'], 'read ratio'), 'read median ratio mismatch')
            batch_count += len(raw)
    reads = sorted(reads, key=lambda size: size['N'])
    # Print results only after every input passes validation.
    for view in ['dense', 'sparse']:
        for partner in ['js', 'wasm']:
            rows = [p for p in pairs if p['view'] == view and p['partner'] == partner]
            print(view, partner, 'p95 TS/Rust median/min/max', spread([p['p95Ratio'] for p in rows]),
                  'paced Rust/TS', spread([p['rateRatio'] for p in rows]))
    for size in reads:
        for phase, p in size['phases'].items():
            ratios = [x['global_ns'] / x['author_ns'] for x in p['raw']]
            print(size['N'], phase, 'global/author median/min/max', spread(ratios))
    print(f'SDK: {p95_hits}/{len(pairs)} hit 100x for p95; {rate_hits}/{len(pairs)} for paced rate. '
          f'{batch_count} Rust read batches verified. {timestamp_count} timestamp pairs checked.')
    return pairs, reads


def render(pairs, reads):
    import matplotlib
    matplotlib.use('Agg')
    import matplotlib.pyplot as plt
    from matplotlib.ticker import FuncFormatter
    plt.rcParams.update({'font.family': 'DejaVu Sans', 'font.size': 12,
                         'axes.spines.top': False, 'axes.spines.right': False,
                         'figure.facecolor': 'white', 'axes.facecolor': 'white',
                         'savefig.facecolor': 'white', 'text.color': '#17212b',
                         'axes.labelcolor': '#17212b', 'xtick.color': '#17212b',
                         'ytick.color': '#17212b'})
    blue, orange = '#0072B2', '#D55E00'
    fig, ax = plt.subplots(figsize=(9, 5.8), dpi=200)
    groups = [(v, t) for v in ['dense', 'sparse'] for t in ['js', 'wasm']]
    for idx, (v, t) in enumerate(groups):
        rows = [p for p in pairs if p['view'] == v and p['partner'] == t]
        for rt, offset, color, marker in [('rust', -.16, blue, 'o'), ('ts', .16, orange, 's')]:
            mid, lo, hi = spread([p['runs'][rt]['p95Ms'] for p in rows])
            ax.errorbar(mid, idx + offset, xerr=[[mid-lo], [hi-mid]], fmt=marker,
                        color=color, capsize=5, markersize=7, linewidth=2,
                        label=('Rust' if rt == 'rust' else 'TS') if idx == 0 else None)
            ax.annotate(f'{mid:.2f}', (mid, idx+offset), xytext=(7, -4),
                        textcoords='offset points', fontsize=11)
        ax.text(51, idx, f"{median(p['p95Ratio'] for p in rows):.2f}x", va='center',
                ha='right', weight='bold', fontsize=12)
    ax.set_yticks(range(4), [f"{v.title()}\n{'JS' if t == 'js' else 'Full-WASM'}" for v,t in groups])
    ax.invert_yaxis();ax.set_xlim(0, 53);ax.set_xticks([0,10,20,30,40,50])
    ax.set_xlabel('External p95 latency (ms) · lower is faster')
    ax.grid(axis='x', alpha=.18);ax.set_axisbelow(True)
    ax.legend(loc='upper center', bbox_to_anchor=(.5, 1.16), ncol=2, frameon=False)
    fig.suptitle('512-event SDK adapters', fontsize=18, x=.12, ha='left', y=.98, weight='bold')
    fig.text(.12,.89,'Dots: median of 3 runs; whiskers: observed min–max', fontsize=11)
    hits = sum(p['p95Ratio'] >= 100 for p in pairs)
    fig.text(.12,.04,f'Right labels: median paired TS/Rust p95 ratio. {hits}/{len(pairs)} hit 100x.\nConditional post hoc identity correction; native batching/output included.',fontsize=10)
    fig.subplots_adjust(left=.19,right=.96,top=.80,bottom=.22)
    fig.savefig(HERE/'sdk-p95.png',dpi=200);plt.close(fig)
    fig, axes = plt.subplots(1,2,figsize=(9,5.8),dpi=200)
    for ax, phase, color in zip(axes, ['prefill','final'], [blue,orange]):
        for j, r in enumerate(reads):
            vals=[x['global_ns']/x['author_ns'] for x in r['phases'][phase]['raw']]
            mid,lo,hi=spread(vals)
            ax.errorbar(j,mid,yerr=[[mid-lo],[hi-mid]],fmt='o',color=color,capsize=5,linewidth=2)
            ax.annotate(f'{mid:,.2f}x',(j,mid),xytext=(0,10),textcoords='offset points',ha='center',fontsize=11)
        ax.set_xticks([0,1,2],['512','8,192','65,536']);ax.set_xlim(-.5,2.5)
        ax.set_xlabel('Final retained event count N');ax.grid(axis='y',alpha=.18)
        if phase=='prefill':
            ax.set_yscale('log');ax.set_ylim(1,30000);ax.set_yticks([1,10,100,1000,10000]);ax.yaxis.set_major_formatter(FuncFormatter(lambda x,pos:f'{x:,.0f}x'))
            ax.set_title('Prefill · 16-row partial page\nLog scale',fontsize=12)
        else:
            ax.set_ylim(0,5.5);ax.set_yticks([0,1,2,3,4,5]);ax.yaxis.set_major_formatter(FuncFormatter(lambda x,pos:f'{x:g}x'))
            ax.axhline(1,color='#666666',ls=':',lw=1);ax.set_title('Final · 50-row full page\nLinear scale',fontsize=12)
    axes[0].set_ylabel('Global / author read time · higher favors author')
    fig.suptitle('Rust-only sparse warm reads',fontsize=18,x=.10,ha='left',y=.98,weight='bold')
    fig.text(.10,.89,'Median paired ratio; whiskers: 7-batch min–max. No TS comparison.',fontsize=11)
    fig.text(.10,.03,'One process per N; 300 reads/path/batch. Prefill scans all unmatched rows;\nfinal global scan stops after 399 visits. Host pressure/throttling limits inference.',fontsize=10)
    fig.subplots_adjust(left=.12,right=.97,top=.77,bottom=.23,wspace=.38)
    fig.savefig(HERE/'rust-warm-reads.png',dpi=200);plt.close(fig)

if __name__ == '__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--render',action='store_true',help='Render charts with existing matplotlib')
    args=parser.parse_args()
    pairs,reads=verify()
    if args.render:render(pairs,reads)
