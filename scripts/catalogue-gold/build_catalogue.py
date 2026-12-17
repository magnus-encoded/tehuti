import argparse

from action_snapshot import read_snapshot


def leaf_paths(entries):
    parents = {(item['app'], tuple(item['menu_path'][:length]))
               for item in entries for length in range(1, len(item['menu_path']) + 1)}
    return sorted({' > '.join(item['menu_path'] + [item['label']])
                   for item in entries
                   if (item['app'], tuple(item['menu_path'] + [item['label']])) not in parents
                   and not item.get('has_submenu', False)
                   and not (not item['menu_path'] and (item.get('role') == 'menu' or item.get('parent_role') in ('menu bar', 'popup menu')))})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('snapshot')
    args = parser.parse_args()
    print('\n'.join(leaf_paths(read_snapshot(args.snapshot))))


if __name__ == '__main__':
    main()
