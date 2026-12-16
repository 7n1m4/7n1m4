// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/settings/settings_catalog.dart';

void main() {
  group('settings_catalog ids and structure', () {
    test('every node id is unique and present in topology nodesById', () {
      final nodes = settingsCatalogTopology.nodesById;
      final ids = nodes.keys.toSet();
      expect(ids.length, nodes.length);
      for (final id in ids) {
        expect(nodes[id], isNotNull, reason: 'topology missing node $id');
      }
    });

    test('every area id is registered with kind area and parent hub', () {
      final areas = <String>{
        'area-card',
        'area-models',
        'area-memory',
        'area-modules',
        'area-providers',
        'area-sessions',
        'area-data',
        'area-system',
        'area-stage',
        'area-scene',
        'area-docs',
        'area-about',
      };
      for (final id in areas) {
        final node = settingsCatalogTopology.nodesById[id];
        expect(node, isNotNull, reason: 'missing area $id');
        expect(node!.kind, CatalogNodeKind.area);
        expect(node.parentId, 'hub');
        expect(node.route, isNotEmpty, reason: 'area $id has empty route');
        expect(node.label, isNotEmpty, reason: 'area $id has empty label');
      }
    });

    test('every node has a non-empty label; pages and areas have non-empty routes', () {
      for (final node in settingsCatalogTopology.nodesById.values) {
        expect(node.label, isNotEmpty, reason: 'empty label for ${node.id}');
        if (node.kind == CatalogNodeKind.page || node.kind == CatalogNodeKind.area) {
          expect(node.route, isNotEmpty, reason: 'empty route for ${node.id}');
        }
      }
    });

    test('resolveSettingsPath returns root-anchored paths for known nodes and hub for unknown', () {
      expect(resolveSettingsPath(settingsCatalogTopology, 'hub'), <String>['hub']);
      expect(
        resolveSettingsPath(settingsCatalogTopology, 'sys-general'),
        <String>['hub', 'area-system', 'sys-general'],
      );
      expect(
        resolveSettingsPath(settingsCatalogTopology, 'mem-dream-signals'),
        <String>['hub', 'area-memory', 'mem-dream-signals'],
      );
      expect(resolveSettingsPath(settingsCatalogTopology, 'does-not-exist'), <String>['hub']);
      expect(resolveSettingsPath(settingsCatalogTopology, ''), <String>['hub']);
    });

    test('orderedChildren excludes hidden and deprecated nodes and sorts by order', () {
      final children = settingsCatalogTopology.orderedChildren('area-modules');
      expect(children.map((node) => node.id).toList(), <String>['mod-audio-llm', 'mod-dating-sim']);
      final artistry = settingsCatalogTopology.nodesById['mod-artistry']!;
      expect(artistry.visible, isFalse);
      expect(children.map((node) => node.id), isNot(contains('mod-artistry')));
      final orders =
          settingsCatalogTopology.orderedChildren('hub').map((node) => node.order).toList();
      for (var i = 1; i < orders.length; i++) {
        expect(orders[i - 1] <= orders[i], isTrue, reason: 'orders not ascending at $i');
      }
    });

    test('visible getter reflects hidden and deprecated flags', () {
      final hidden = settingsCatalogTopology.nodesById['area-scene']!;
      final deprecated = settingsCatalogTopology.nodesById['mod-artistry']!;
      final visible = settingsCatalogTopology.nodesById['area-system']!;
      expect(hidden.visible, isFalse);
      expect(deprecated.visible, isFalse);
      expect(visible.visible, isTrue);
    });
  });
}
