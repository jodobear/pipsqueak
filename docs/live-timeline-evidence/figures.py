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

def verify():
    pairs = load('sdk-pairs.json')
    observations = load('sdk-observations.json')
    assert len(pairs) == 12
    for p in pairs:
        for rt, r in p['runs'].items():
            key = f"{p['view']}/{p['partner']}/{p['index']}/{rt}"
            lat = sorted(obs - send for send, obs in observations[key])
            assert len(lat) == r['eligible'] == (383 if p['view'] == 'dense' else 48)
            assert lat[math.ceil(.95 * len(lat)) - 1] == r['p95Ms']
            assert math.isclose(1149000 / r['pacedWindowMs'], r['pacedRate'])
        assert p['p95Ratio'] == p['runs']['ts']['p95Ms'] / p['runs']['rust']['p95Ms']
        assert p['rateRatio'] == p['runs']['rust']['pacedRate'] / p['runs']['ts']['pacedRate']
        assert p['p95Ratio'] < 100 and p['rateRatio'] < 100
    for view in ['dense', 'sparse']:
        for partner in ['js', 'wasm']:
            rows = [p for p in pairs if p['view'] == view and p['partner'] == partner]
            print(view, partner, 'p95 TS/Rust median/min/max', spread([p['p95Ratio'] for p in rows]),
                  'paced Rust/TS', spread([p['rateRatio'] for p in rows]))
    reads = load('rust-read-batches.json')
    for size in reads:
        for phase, p in size['phases'].items():
            raw = p['raw']
            assert len(raw) == 7 and all(x['rounds'] == 300 for x in raw)
            ratios = [x['global_ns'] / x['author_ns'] for x in raw]
            assert median(ratios) == p['medianRatio']
            print(size['N'], phase, 'global/author median/min/max', spread(ratios))
    print('SDK: 0/12 hit 100x for p95; 0/12 for paced rate. 42 Rust read batches verified.')
    return pairs, reads

def render(pairs, reads):
    import matplotlib
    matplotlib.use('Agg')
    import matplotlib.pyplot as plt
    from matplotlib.ticker import LogLocator, FuncFormatter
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
    fig.text(.12,.04,'Right labels: median paired TS/Rust p95 ratio. 0/12 hit 100x.\nConditional post hoc identity correction; native batching/output included.',fontsize=10)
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
