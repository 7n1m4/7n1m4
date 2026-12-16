// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/settings/settings_catalog.dart';
import 'package:anima_control/features/settings/settings_search.dart';

SettingsTopologyNode _node(
  String id, {
  String? parentId,
  String? clusterGroup,
  CatalogNodeKind kind = CatalogNodeKind.page,
  String? label,
}) =>
    SettingsTopologyNode(
      id: id,
      label: label ?? id,
      shortLabel: label ?? id,
      order: 0,
      parentId: parentId,
      children: const <String>[],
      kind: kind,
      route: '/settings/$id',
      clusterGroup: clusterGroup,
    );

SettingsSearchItem _catalogItemFor(SettingsTopologyNode node) {
  final topology = SettingsTopology(
    rootId: 'hub',
    nodesById: <String, SettingsTopologyNode>{'hub': node, node.id: node},
  );
  // hub id == node.id when node is hub would dedupe; single-node map below
  // is sufficient because build skips rootId only.
  final only = SettingsTopology(
    rootId: 'hub-root',
    nodesById: <String, SettingsTopologyNode>{
      'hub-root': _node('hub-root', kind: CatalogNodeKind.root),
      node.id: node,
    },
  );
  final index = SettingsSearchIndex.build(topology: only);
  expect(index.items, hasLength(1), reason: 'topology: $topology');
  return index.items.single;
}

SettingsSearchItem _providerItem(Map<String, dynamic> provider) {
  final index = SettingsSearchIndex.build(
    topology: const SettingsTopology(rootId: 'r', nodesById: {}),
    providers: [provider],
  );
  return index.items.single;
}

SettingsSearchItem _cardItem(Map<String, dynamic> card) {
  final index = SettingsSearchIndex.build(
    topology: const SettingsTopology(rootId: 'r', nodesById: {}),
    cards: [card],
  );
  return index.items.single;
}

void main() {
  group('_catalogCategory prov-cat parent mapping', () {
    const cases = <String, String>{
      'prov-cat-chat': 'Providers (Chat)',
      'prov-cat-speech': 'Providers (Speech)',
      'prov-cat-stt': 'Providers (Hearing)',
      'prov-cat-artistry': 'Providers (Artistry)',
      'prov-cat-motion': 'Providers (Motion)',
      'prov-cat-cloud': 'Providers (Cloud)',
    };
    for (final entry in cases.entries) {
      test('${entry.key} -> ${entry.value}', () {
        final item =
            _catalogItemFor(_node('n1', parentId: entry.key));
        expect(item.category, entry.value);
      });
    }

    test('other known parents map too', () {
      expect(_catalogItemFor(_node('a', parentId: 'area-system')).category,
          'System Preferences');
      expect(_catalogItemFor(_node('b', parentId: 'area-memory')).category,
          'Memory Systems');
    });
  });

  group('_catalogCategory fallback to group / Settings', () {
    test('unknown parent with no group -> Settings', () {
      expect(
          _catalogItemFor(_node('x', parentId: 'no-such-parent')).category,
          'Settings');
    });

    test('unknown parent falls through to non-empty group', () {
      expect(
          _catalogItemFor(_node('x',
                  parentId: 'no-such-parent', clusterGroup: 'Appearance'))
              .category,
          'Appearance');
    });

    test('no parent, null group -> Settings', () {
      expect(_catalogItemFor(_node('x')).category, 'Settings');
    });

    test('empty group -> Settings', () {
      expect(_catalogItemFor(_node('x', clusterGroup: '')).category,
          'Settings');
    });

    test('whitespace-only group -> Settings', () {
      expect(_catalogItemFor(_node('x', clusterGroup: '   ')).category,
          'Settings');
    });

    test('non-empty group preserved verbatim (trimmed)', () {
      expect(
          _catalogItemFor(_node('x', clusterGroup: '  Privacy  ')).category,
          'Privacy');
    });

    test('CJK characters stripped from group', () {
      expect(
          _catalogItemFor(_node('x', clusterGroup: '内存Memory设定')).category,
          'Memory');
    });

    test('CJK-only group becomes empty -> Settings', () {
      expect(_catalogItemFor(_node('x', clusterGroup: '設定')).category,
          'Settings');
    });

    test('known parent wins over group', () {
      expect(
          _catalogItemFor(_node('x',
                  parentId: 'prov-cat-chat', clusterGroup: 'Ignored'))
              .category,
          'Providers (Chat)');
    });
  });

  group('_catalogCategory kind overrides', () {
    test('tool kind -> Developer Tools', () {
      expect(
          _catalogItemFor(_node('t',
                  kind: CatalogNodeKind.tool, parentId: 'prov-cat-chat'))
              .category,
          'Developer Tools');
    });

    test('area kind -> Primary Page', () {
      expect(
          _catalogItemFor(_node('a',
                  kind: CatalogNodeKind.area, parentId: 'prov-cat-chat'))
              .category,
          'Primary Page');
    });

    test('tool/area kinds carry node and catalog kind', () {
      final tool = _catalogItemFor(_node('t', kind: CatalogNodeKind.tool));
      expect(tool.kind, SettingsSearchKind.catalog);
      expect(tool.node?.id, 't');
    });
  });

  group('_providerItem', () {
    test('deployment string included in keywords', () {
      final item = _providerItem({
        'id': 'p1',
        'name': 'OpenAI',
        'category': 'chat',
        'deployment': 'azure-eastus-deployment',
      });
      expect(item.keywords, contains('azure-eastus-deployment'));
    });

    test('non-string deployment omitted', () {
      final item = _providerItem({
        'id': 'p1',
        'name': 'OpenAI',
        'category': 'chat',
        'deployment': 42,
      });
      expect(item.keywords, isNot(contains(42)));
      expect(item.keywords, isNot(contains('42')));
    });

    test('tasks list mapped to strings in keywords', () {
      final item = _providerItem({
        'id': 'p1',
        'name': 'Local',
        'category': 'chat',
        'tasks': ['chat', 'embedding', 7],
      });
      expect(item.keywords, containsAll(<String>['chat', 'embedding', '7']));
    });

    test('missing tasks is ok', () {
      final item = _providerItem(
          {'id': 'p1', 'name': 'Local', 'category': 'chat'});
      expect(item.title, 'Local');
      expect(item.keywords, containsAll(<String>['p1', 'Local', 'chat']));
    });

    test('non-list tasks ignored', () {
      final item = _providerItem({
        'id': 'p1',
        'name': 'Local',
        'category': 'chat',
        'tasks': 'chat',
      });
      // 'chat' still present via categoryKey, but no crash and no dup task
      // expansion beyond category/model/deployment.
      expect(item.title, 'Local');
    });

    test('empty category -> Providers', () {
      final item = _providerItem({'id': 'p1', 'name': 'Local'});
      expect(item.category, 'Providers');
    });

    test('empty-string category -> Providers', () {
      final item =
          _providerItem({'id': 'p1', 'name': 'Local', 'category': ''});
      expect(item.category, 'Providers');
    });

    test('unknown category -> Providers (key)', () {
      final item = _providerItem(
          {'id': 'p1', 'name': 'Local', 'category': 'quantum'});
      expect(item.category, 'Providers (quantum)');
    });

    test('known category mapping', () {
      expect(
          _providerItem({'id': 'p', 'name': 'S', 'category': 'speech'})
              .category,
          'Providers (Speech)');
      expect(
          _providerItem(
                  {'id': 'p', 'name': 'S', 'category': 'transcription'})
              .category,
          'Providers (Hearing)');
    });

    test('kind used as categoryKey when category absent', () {
      final item = _providerItem({'id': 'p1', 'kind': 'speech'});
      expect(item.title, 'speech');
      expect(item.category, 'Providers (Speech)');
    });

    test('route encodes provider id', () {
      final item = _providerItem({'id': 'my prov', 'name': 'Local'});
      expect(item.route, '/settings/providers/${Uri.encodeComponent('my prov')}');
      expect(item.id, 'prov-my prov');
    });
  });

  group('_cardItem', () {
    test('empty name -> Unnamed Character', () {
      final item = _cardItem({'id': 'c1', 'name': ''});
      expect(item.title, 'Unnamed Character');
      expect(item.description, contains('Unnamed Character'));
    });

    test('missing name -> Unnamed Character', () {
      expect(_cardItem({'id': 'c1'}).title, 'Unnamed Character');
    });

    test('route contains encoded id', () {
      const rawId = 'a b/c?d&e';
      final item = _cardItem({'id': rawId, 'name': 'Mika'});
      expect(item.route,
          '/settings/airi-card?cardId=${Uri.encodeQueryComponent(rawId)}');
      expect(item.route, isNot(contains(rawId)));
    });

    test('keywords include lowercase title', () {
      final item = _cardItem({'id': 'c1', 'name': 'MiKa Chan'});
      expect(item.keywords, containsAll(<String>[
        'character',
        'card',
        'mika chan',
        'c1',
      ]));
      expect(item.title, 'MiKa Chan');
      expect(item.category, 'Character Card');
      expect(item.kind, SettingsSearchKind.card);
    });
  });

  group('end-to-end search over catalog+providers+cards', () {
    SettingsSearchIndex buildIndex() {
      final topology = SettingsTopology(
        rootId: 'hub-root',
        nodesById: <String, SettingsTopologyNode>{
          'hub-root': _node('hub-root', kind: CatalogNodeKind.root),
          'chat-page': _node('chat-page',
              parentId: 'prov-cat-chat', label: 'Chat Providers'),
          'speech-page': _node('speech-page',
              parentId: 'prov-cat-speech', label: 'Speech Voice'),
          'sys-page': _node('sys-page',
              parentId: 'area-system', label: 'Connection Setup'),
        },
      );
      return SettingsSearchIndex.build(
        topology: topology,
        providers: const [
          {
            'id': 'p-openai',
            'name': 'OpenAI',
            'category': 'chat',
            'deployment': 'gpt-prod',
            'tasks': ['chat'],
          },
          {
            'id': 'p-kokoro',
            'name': 'Kokoro',
            'category': 'speech',
            'tasks': ['synthesis'],
          },
        ],
        cards: const [
          {'id': 'card-1', 'name': 'Mika'},
          {'id': 'card-2', 'name': 'Ren'},
        ],
      );
    }

    test('case-insensitive keyword match finds provider by deployment', () {
      final results = buildIndex().search('GPT-PROD');
      expect(results.map((i) => i.id), contains('prov-p-openai'));
    });

    test('title match is case-insensitive', () {
      final results = buildIndex().search('mika');
      expect(results.map((i) => i.id), contains('card-card-1'));
      expect(results.map((i) => i.id), isNot(contains('card-card-2')));
    });

    test('catalog category match surfaces catalog item', () {
      final results = buildIndex().search('providers (speech)');
      expect(results.map((i) => i.id), contains('speech-page'));
    });

    test('task keyword match finds provider', () {
      final results = buildIndex().search('synthesis');
      expect(results.map((i) => i.id), ['prov-p-kokoro']);
    });

    test('non-matching query excludes everything', () {
      expect(buildIndex().search('zzz-no-such-term'), isEmpty);
    });

    test('id alone does not make a term match', () {
      // 'card-1' appears only in id/route/keywords? Card keywords include id,
      // so use catalog id that is also a keyword would match; instead verify
      // a route-only fragment for provider route prefix does not match.
      final results = buildIndex().search('/settings/providers/');
      expect(results, isEmpty);
    });
  });
}
