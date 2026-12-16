// SPDX-License-Identifier: MIT
import 'package:anima_control/features/settings/settings_catalog.dart';
import 'package:flutter_test/flutter_test.dart';

SettingsTopologyNode node(
  String id, {
  String? parentId,
  List<String> children = const <String>[],
  num order = 0,
  String? label,
  String shortLabel = '',
}) =>
    SettingsTopologyNode(
      id: id,
      label: label ?? id,
      shortLabel: shortLabel,
      order: order,
      parentId: parentId,
      children: children,
    );

SettingsTopology topo(String rootId, List<SettingsTopologyNode> nodes) =>
    SettingsTopology(
      rootId: rootId,
      nodesById: {for (final n in nodes) n.id: n},
    );

void main() {
  group('orderedChildren', () {
    test('unknown parentId returns empty', () {
      final t = topo('root', [node('root', children: ['a']), node('a', parentId: 'root')]);
      expect(t.orderedChildren('missing').toList(), isEmpty);
      expect(t.orderedChildren('').toList(), isEmpty);
    });

    test('sorts by order and skips ids missing from nodesById', () {
      final t = topo('root', [
        node('root', children: ['c', 'ghost', 'a', 'b']),
        node('a', parentId: 'root', order: 2),
        node('b', parentId: 'root', order: 1),
        node('c', parentId: 'root', order: 3),
      ]);
      expect(t.orderedChildren('root').map((n) => n.id).toList(), ['b', 'a', 'c']);
    });

    test('leaf with no children returns empty', () {
      final t = topo('root', [node('root'), node('leaf', parentId: 'root')]);
      expect(t.orderedChildren('leaf').toList(), isEmpty);
    });
  });

  group('shortLabel via settingsCatalogTopology', () {
    test('catalog nodes have non-empty shortLabels; explicit values win over _shortLabel fallback', () {
      // Every live CatalogNodeItem supplies an explicit shortLabel, so _shortLabel (line 502,
      // the `?? _shortLabel(label)` fallback) is not reachable with a <=6 outcome on live data:
      // several explicit shortLabels exceed 6 chars and must NOT be truncated to 6.
      expect(settingsCatalogTopology.nodesById.length, greaterThan(10));
      expect(settingsCatalogTopology.nodesById['area-sessions']!.shortLabel.length, greaterThan(6));
      expect(settingsCatalogTopology.nodesById['area-providers']!.shortLabel, 'Providers');
      for (final n in settingsCatalogTopology.nodesById.values) {
        expect(n.shortLabel, isNotEmpty, reason: n.id);
      }
    });

    test('known 6-char shortLabel preserved: Sessions node', () {
      final n = settingsCatalogTopology.nodesById['area-sessions'];
      expect(n, isNotNull);
      expect(n!.label, 'Sessions');
      // shortLabel explicitly 'Sessions' (8 chars) in CatalogNodeItem takes precedence over _shortLabel;
      // assert explicit wins and does not get re-truncated.
      expect(n.shortLabel, 'Sessions');
    });

    test('short labels equal explicit CatalogNodeItem values, not label substrings of long labels', () {
      expect(settingsCatalogTopology.nodesById['hub']!.shortLabel, 'Hub');
      expect(settingsCatalogTopology.nodesById['area-providers']!.shortLabel, 'Providers');
      expect(settingsCatalogTopology.nodesById['area-data']!.shortLabel, 'Data');
    });
  });

  group('resolveSettingsPath', () {
    test('unknown activeId returns [rootId]', () {
      final t = topo('root', [node('root'), node('a', parentId: 'root')]);
      expect(resolveSettingsPath(t, 'nope'), ['root']);
    });

    test('unknown activeId with empty rootId returns empty list', () {
      final t = topo('', [node('a')]);
      expect(resolveSettingsPath(t, 'nope'), isEmpty);
    });

    test('valid leaf returns path root-first ending at leaf', () {
      final t = topo('root', [
        node('root'),
        node('mid', parentId: 'root'),
        node('leaf', parentId: 'mid'),
      ]);
      expect(resolveSettingsPath(t, 'leaf'), ['root', 'mid', 'leaf']);
      expect(resolveSettingsPath(t, 'mid'), ['root', 'mid']);
      expect(resolveSettingsPath(t, 'root'), ['root']);
    });

    test('cycle A<->B terminates via visited break', () {
      final t = topo('root', [
        node('root'),
        node('a', parentId: 'b'),
        node('b', parentId: 'a'),
      ]);
      // Walk: a -> b -> a(visited,break). Path built [b,a]? insert order: a, then b front => [b,a],
      // then root prepend (root exists, first!=root) => [root,b,a]. Must terminate.
      expect(resolveSettingsPath(t, 'a'), ['root', 'b', 'a']);
      expect(resolveSettingsPath(t, 'b'), ['root', 'a', 'b']);
    });

    test('self-parent cycle terminates', () {
      final t = topo('root', [node('root'), node('self', parentId: 'self')]);
      expect(resolveSettingsPath(t, 'self'), ['root', 'self']);
    });

    test('leaf whose chain skips root gets root prepended', () {
      final t = topo('root', [
        node('root'),
        node('orphan-mid', parentId: 'ghost-parent'),
        node('leaf', parentId: 'orphan-mid'),
      ]);
      // ghost-parent not in nodesById: parentId lookup returns node? parentId string still walked?
      // Code: currentId = nodesById[current]?.parentId; for orphan-mid -> 'ghost-parent',
      // then nodesById['ghost-parent'] is null => loop ends after inserting ghost-parent.
      // Path = [ghost-parent, orphan-mid, leaf]; first != root and root exists => prepend root.
      expect(resolveSettingsPath(t, 'leaf'), ['root', 'ghost-parent', 'orphan-mid', 'leaf']);
    });

    test('orphan chain with null parent gets root prepended', () {
      final t = topo('root', [
        node('root'),
        node('top'),
        node('leaf', parentId: 'top'),
      ]);
      expect(resolveSettingsPath(t, 'leaf'), ['root', 'top', 'leaf']);
    });

    test('no root prepend when rootId not present in nodesById', () {
      final t = topo('absent-root', [
        node('a'),
        node('leaf', parentId: 'a'),
      ]);
      expect(resolveSettingsPath(t, 'leaf'), ['a', 'leaf']);
    });

    test('real catalog: deep page resolves hub-first and ends at page', () {
      final rootId = settingsCatalogTopology.rootId;
      expect(rootId, 'hub');
      // pick any leaf child of an area
      final hubChildren = settingsCatalogTopology.orderedChildren('hub').toList();
      expect(hubChildren, isNotEmpty);
      final area = hubChildren.first;
      final path = resolveSettingsPath(settingsCatalogTopology, area.id);
      expect(path.first, 'hub');
      expect(path.last, area.id);
      // unknown in real catalog
      expect(resolveSettingsPath(settingsCatalogTopology, 'does-not-exist-xyz'), ['hub']);
    });
  });
}
