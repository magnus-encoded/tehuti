import argparse
import json
import re
import sys
from pathlib import Path

DESTRUCTIVE_WORDS = frozenset(('delete', 'remove', 'quit', 'discard', 'erase', 'trash', 'exit'))


def destructive(label):
    return bool(DESTRUCTIVE_WORDS.intersection(re.findall(r'\w+', label.casefold())))


def ordered(actions):
    return sorted(actions, key=lambda item: (item['app'], item['menu_path'], item['label'], item.get('shortcut', ''), item['destructive']))


def read_snapshot(path):
    actions = json.loads(Path(path).read_text())
    if not isinstance(actions, list):
        raise ValueError('snapshot must be a list')
    for item in actions:
        if not isinstance(item, dict) or set(item) - {'app', 'menu_path', 'label', 'shortcut', 'destructive', 'role', 'parent_role', 'has_submenu'}:
            raise ValueError('invalid action fields')
        if not all(isinstance(item.get(key), str) and item[key] for key in ('app', 'label')):
            raise ValueError('app and label must be nonempty strings')
        if not isinstance(item.get('menu_path'), list) or not all(isinstance(part, str) and part for part in item['menu_path']):
            raise ValueError('menu_path must contain nonempty strings')
        if type(item.get('destructive')) is not bool or ('shortcut' in item and not isinstance(item['shortcut'], str)):
            raise ValueError('invalid destructive or shortcut')
        if 'role' in item and item['role'] not in ('menu', 'menu item', 'check menu item', 'radio menu item'):
            raise ValueError('invalid menu role')
        if 'has_submenu' in item and type(item['has_submenu']) is not bool:
            raise ValueError('invalid submenu flag')
        if 'parent_role' in item and not isinstance(item['parent_role'], str):
            raise ValueError('invalid parent role')
    if len({json.dumps(item, sort_keys=True) for item in actions}) != len(actions):
        raise ValueError('duplicate actions')
    return ordered(actions)


def snapshot_diff(before, after):
    lost = [item for item in before if item not in after]
    added = [item for item in after if item not in before]
    renamed = []
    for key in ('menu_path', 'label'):
        pairs = []
        for old in lost:
            matches = [new for new in added if old['app'] == new['app'] and old[key] == new[key] and
                       (old['label'] != new['label'] or old['menu_path'] != new['menu_path'])]
            if len(matches) == 1:
                new = matches[0]
                reverse = [other for other in lost if other['app'] == new['app'] and other[key] == new[key]]
                if len(reverse) == 1:
                    pairs.append((old, new))
        for old, new in pairs:
            lost.remove(old)
            added.remove(new)
            renamed.append({'before': old, 'after': new})
    return {'added': ordered(added), 'lost': ordered(lost), 'renamed': sorted(renamed, key=lambda pair: (pair['before']['app'], pair['before']['menu_path'], pair['before']['label']))}


def walk_tree(root):
    pending = [(root, ())]
    visited = set()
    while pending:
        node, ancestors = pending.pop()
        if node in visited:
            continue
        visited.add(node)
        if len(visited) > 100000:
            raise RuntimeError('accessibility tree exceeds 100000 nodes')
        yield node, ancestors
        children = [node.get_child_at_index(index) for index in range(node.get_child_count())]
        pending.extend((child, ancestors + (node,)) for child in reversed(children) if child is not None)


def accelerator(binding):
    fields = (binding or '').split(';')
    if len(fields) != 3:
        return ''
    _mnemonic, _full_key_path, shortcut = fields
    return shortcut


def harvest(app_name):
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
    desktop = Atspi.get_desktop(0)
    count = desktop.get_child_count()
    if count < 0:
        raise RuntimeError('AT-SPI registry unavailable')
    apps = [desktop.get_child_at_index(index) for index in range(count)]
    matches = [app for app in apps if app.get_name() == app_name]
    if len(matches) != 1:
        raise ValueError(f'expected one app named {app_name!r}, found {len(matches)}')
    menu_roles = {Atspi.Role.MENU, Atspi.Role.MENU_ITEM, Atspi.Role.CHECK_MENU_ITEM, Atspi.Role.RADIO_MENU_ITEM}
    actions = []
    for node, ancestors in walk_tree(matches[0]):
        if node.get_role() not in menu_roles or not node.get_name():
            continue
        action = node.get_action_iface()
        if action is None or action.get_n_actions() == 0:
            continue
        label = node.get_name()
        path = [parent.get_name() for parent in ancestors if parent.get_role() in menu_roles and parent.get_name()]
        item = {'app': app_name, 'menu_path': path, 'label': label, 'destructive': destructive(label), 'role': node.get_role_name()}
        item['has_submenu'] = any(child.get_role() in {Atspi.Role.MENU, Atspi.Role.POPUP_MENU}
                                  for index in range(node.get_child_count())
                                  if (child := node.get_child_at_index(index)) is not None)
        if ancestors:
            item['parent_role'] = ancestors[-1].get_role_name()
        shortcuts = sorted({shortcut for index in range(action.get_n_actions())
                            if (shortcut := accelerator(action.get_key_binding(index)))})
        if shortcuts:
            item['shortcut'] = ';'.join(shortcuts)
        if item not in actions:
            actions.append(item)
    if not actions:
        raise ValueError(f'no menu actions exposed by {app_name!r}')
    return ordered(actions)


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('harvest').add_argument('app')
    diff = commands.add_parser('diff')
    diff.add_argument('before')
    diff.add_argument('after')
    args = parser.parse_args()
    try:
        result = harvest(args.app) if args.command == 'harvest' else snapshot_diff(read_snapshot(args.before), read_snapshot(args.after))
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except (ValueError, RuntimeError, OSError, ImportError) as error:
        parser.exit(1, f'{error}\n')


if __name__ == '__main__':
    main()
