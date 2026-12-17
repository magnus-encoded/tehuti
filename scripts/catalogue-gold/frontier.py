import json
import os
from pathlib import Path
import subprocess
import sys

INSTRUCTIONS = '''Rank the focused app's real menu actions for the spoken transcript.
Return only a JSON object with probabilities: a map from exact menu paths to probabilities.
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
    schema = {'type': 'object', 'properties': {'probabilities': {
        'type': 'object', 'additionalProperties': {'type': 'number', 'minimum': 0, 'maximum': 1}}},
        'required': ['probabilities'], 'additionalProperties': False}
    run = subprocess.run(
        ['claude', '-p', '--model', 'opus', '--tools', '', '--strict-mcp-config',
         '--mcp-config', '{"mcpServers":{}}', '--setting-sources', '',
         '--no-session-persistence', '--output-format', 'json',
         '--system-prompt', INSTRUCTIONS, '--json-schema', json.dumps(schema)],
        input=json.dumps(request), capture_output=True, text=True, check=True, timeout=180)
    (directory / f'{index:03d}.response.json').write_text(run.stdout)
    envelope = json.loads(run.stdout)
    if envelope.get('is_error'):
        raise ValueError(envelope.get('result', 'frontier failed'))
    probabilities = envelope['structured_output']['probabilities']
    ordered = sorted(probabilities, key=lambda path: -probabilities[path])
    return {'ranked': [] if ordered[0] == '__none__' else [p for p in ordered if p != '__none__'],
            'probabilities': probabilities,
            'model': list(envelope.get('modelUsage', {}))}


if __name__ == '__main__':
    json.dump(rank(json.load(sys.stdin)), sys.stdout)
    print()
