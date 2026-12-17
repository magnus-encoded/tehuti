import argparse
from collections import Counter
import gzip
import json
from pathlib import Path
import subprocess

from score import HERE, summarize


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('results', type=Path)
    parser.add_argument('--base', default='a31e0dae4db77ebc307bb67188b7278b6420762a')
    args = parser.parse_args()
    for app in ('dolphin', 'kate'):
        snapshot = json.loads((HERE / f'gold/{app}.snapshot.json').read_text())
        catalogue = (HERE / f'gold/{app}.catalogue.txt').read_text().splitlines()
        cases = [json.loads(line) for line in (HERE / f'gold/{app}.cases.jsonl').read_text().splitlines()]
        previous = subprocess.check_output(['git', 'show', f'{args.base}:scripts/catalogue-gold/gold/{app}.cases.jsonl'], text=True)
        old = {c['transcript']: c for c in map(json.loads, previous.splitlines())}
        moved = [c['transcript'] for c in cases if c['expected_action'] is None and old[c['transcript']]['expected_action'] is not None]
        restored = [c['transcript'] for c in cases if c['expected_action'] is not None and old[c['transcript']]['expected_action'] is None]
        print(app, 'snapshot', len(snapshot), 'catalogue', len(catalogue),
              'shortcut', sum('shortcut' in a for a in snapshot),
              'difficulty', dict(Counter(c['difficulty'] for c in cases)))
        print('moved to none', moved, 'moved from none', restored)
    print('| Layer | App | Difficulty | N | Top-1 % | Acceptable first % | Retained recall % | p50 ms | p95 ms |')
    print('|---|---|---|---:|---:|---:|---:|---:|---:|')
    for name in ('baseline', 'jev', 'frontier'):
        with gzip.open(args.results / f'{name}.jsonl.gz', 'rt') as trace:
            rows = [json.loads(line) for line in trace]
        saved = json.loads((args.results / f'{name}.json').read_text())
        assert all(saved[k] == v for k, v in summarize(rows).items())
        for app in ('all', 'dolphin', 'kate'):
            app_rows = [r for r in rows if app == 'all' or r['app'] == app]
            for difficulty in ('all', 'easy', 'paraphrase', 'ambiguous', 'none'):
                group = [r for r in app_rows if difficulty == 'all' or r['difficulty'] == difficulty]
                s = summarize(group)
                print(f"| {name} | {app} | {difficulty} | {s['cases']} | {100*s['top1']:.1f} | {100*s['kept_set']:.1f} | {100*s['retained_recall']:.1f} | {s['latency_ms_p50']:.1f} | {s['latency_ms_p95']:.1f} |")
        if name in ('jev', 'frontier'):
            for app in ('all', 'dolphin', 'kate'):
                group = [r for r in rows if app == 'all' or r['app'] == app]
                runs = [r for r in group if r['run_candidate']]
                actions = [r for r in runs if r['top'] is not None]
                print(app, 'run gate', len(runs), 'correct', sum(r['top'] == r['expected_action'] for r in runs),
                      'action candidates', len(actions), 'abstentions', len(runs)-len(actions),
                      'mean kept', sum(len(r['kept']) for r in group)/len(group),
                      'kept sizes', dict(sorted(Counter(len(r['kept']) for r in group).items())))
            for r in rows:
                if r['expected_action'] not in r['kept']:
                    print('retained miss', r['transcript'], 'expected probability', r['response']['probabilities'].get('__none__' if r['expected_action'] is None else r['expected_action'], 0), 'kept', r['kept'])
    print('frontier', json.dumps(json.loads((args.results / 'frontier.json').read_text())))


if __name__ == '__main__':
    main()
