import json
import os
import sys


def rank(request):
    from typesafe_sdk import Choice, TypeSafeClient

    groups = {}
    for action in request['actions']:
        groups.setdefault(action.split(' > ')[0], []).append(action)
    questions = {
        'menu': Choice(
            instructions='Which menu contains the action intended by transcript in the focused app? Choose none if no listed action accomplishes the request.',
            criteria={**{menu: paths for menu, paths in groups.items()},
                      'none': 'No listed menu action accomplishes the request.'}),
    }
    for menu, paths in groups.items():
        questions[menu] = Choice(
            instructions=f'Assuming the intended action is in the {menu} menu, which action best accomplishes transcript? Match the goal, not just the words.',
            criteria={str(i): path for i, path in enumerate(paths)},
        )
    with TypeSafeClient(timeout=90) as client:
        response = client.system_one(
            state={'focused_app': request['app'], 'transcript': request['transcript']},
            questions=questions, model=os.environ.get('TYPESAFE_MODEL', 'jev-1.14.0'))
    menu_probs = response.answers['menu'].probabilities
    probabilities = {'__none__': menu_probs['none']}
    for menu, paths in groups.items():
        conditional = response.answers[menu].probabilities
        probabilities.update({path: menu_probs[menu] * conditional[str(i)]
                              for i, path in enumerate(paths)})
    ordered = sorted(probabilities, key=lambda path: -probabilities[path])
    return {'ranked': [] if ordered[0] == '__none__' else [p for p in ordered if p != '__none__'],
            'probabilities': probabilities, 'model': response.model}


if __name__ == '__main__':
    json.dump(rank(json.load(sys.stdin)), sys.stdout)
    print()
