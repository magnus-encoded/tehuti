import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

MODEL = "gpt-6.1-sol"

INSTRUCTIONS = '''Rank the focused app's real menu actions for the spoken transcript.
Return only a JSON object with options: a list of objects with path and probability.
Each path is an exact menu path or __none__. Do not repeat paths.
Include __none__ for requests no listed menu action accomplishes. Include only nonzero
options, descending probability, summing to one. Match the goal rather than words.
Do not execute commands or actions. Probabilities express uncertainty between alternatives.'''


def rank(request):
    directory = Path(os.environ['FRONTIER_RUN_DIR'])
    directory.mkdir(parents=True, exist_ok=True)
    for index in range(100):
        try:
            with (directory / f'{index:03d}.request.json').open('x') as attempt:
                json.dump(request, attempt)
            break
        except FileExistsError:
            continue
    else:
        raise ValueError('frontier run exhausted its 100-call budget')
    schema = {'type': 'object', 'properties': {'options': {
        'type': 'array', 'items': {'type': 'object', 'properties': {
            'path': {'type': 'string'},
            'probability': {'type': 'number', 'minimum': 0, 'maximum': 1}},
            'required': ['path', 'probability'], 'additionalProperties': False}}},
        'required': ['options'], 'additionalProperties': False}
    with tempfile.TemporaryDirectory() as tmp:
        schema_path = Path(tmp) / 'schema.json'
        output_path = Path(tmp) / 'output.json'
        schema_path.write_text(json.dumps(schema))
        run = subprocess.run(
            ['codex', 'exec', '--model', MODEL, '--ignore-user-config', '--ignore-rules',
             '--ephemeral', '--skip-git-repo-check', '--sandbox', 'read-only', '--json',
             '--output-schema', str(schema_path), '--output-last-message', str(output_path),
             INSTRUCTIONS + '\n' + json.dumps(request)],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, cwd=tmp, timeout=180)
        (directory / f'{index:03d}.response.jsonl').write_text(run.stdout)
        (directory / f'{index:03d}.stderr.txt').write_text(run.stderr)
        run.check_returncode()
        options = json.loads(output_path.read_text())['options']
        probabilities = {option['path']: option['probability'] for option in options}
        if len(probabilities) != len(options):
            raise ValueError('frontier returned duplicate paths')
    events = [json.loads(line) for line in run.stdout.splitlines() if line.strip()]
    usage = next((event['usage'] for event in events if event.get('type') == 'turn.completed'), {})
    ordered = sorted(probabilities, key=lambda path: -probabilities[path])
    return {'ranked': [] if ordered[0] == '__none__' else [p for p in ordered if p != '__none__'],
            'probabilities': probabilities,
            'model': MODEL, 'usage': usage}


if __name__ == '__main__':
    json.dump(rank(json.load(sys.stdin)), sys.stdout)
    print()
