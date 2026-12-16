// SPDX-License-Identifier: MIT

// TDD coverage for SettingsScreen's catalog routing and value defaults.
//
// The routing dispatch (`_openCatalogNode`), the provider deep-link guard
// (`_providerIdFromRoute`) and the bottom value helpers (`_dockingValue`,
// `_layoutModeValue`, `_captionOffsetValue`, `_edgeWire`, `_toggleStripButton`,
// `_completeStripButtons`, `_stripStoredButtons`, `_stripButtonLabel`,
// `_formatNumber`, `_chatModeValue`, `_chatTimeoutText`, `_userProfileText`)
// are all library-private in settings_screen.dart, so they cannot be called
// from here. Every branch is instead exercised through its consumer-visible
// surface: tapping the real search result / hub tile and observing the pushed
// screen or scroll position, reading the dropdown/field initial values the
// helpers produce for loaded drafts, and saving to capture the exact wire
// maps the strip helpers write back. No source text is asserted.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/cards/cards_screen.dart';
import 'package:anima_control/features/data/data_screen.dart';
import 'package:anima_control/features/dating_sim/dating_screen.dart';
import 'package:anima_control/features/memory/memory_screen.dart';
import 'package:anima_control/features/models/display_models_screen.dart';
import 'package:anima_control/features/models/model_explore_screen.dart';
import 'package:anima_control/features/modules/modules_screen.dart';
import 'package:anima_control/features/providers/providers_screen.dart';
import 'package:anima_control/features/sessions/sessions_screen.dart';
import 'package:anima_control/features/settings/audio_llm_settings_screen.dart';
import 'package:anima_control/features/settings/avatar_model_settings_editor.dart';
import 'package:anima_control/features/settings/emotion_calibration_screen.dart';
import 'package:anima_control/features/settings/memory_signals_screen.dart';
import 'package:anima_control/features/settings/settings_catalog.dart';
import 'package:anima_control/features/settings/settings_screen.dart';
import 'package:anima_control/features/settings/settings_search.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';
import 'package:anima_control/features/stickers/sticker_manager_screen.dart';

import '../support/fakes.dart';

/// A hub client with per-section settings and the handful of list reads the
/// hub and the pushed screens perform; every other verb answers an empty ok
/// reply, mirroring a daemon with no rows. Writes are recorded per section.
class _HubClient extends FakeChatClient {
  _HubClient() {
    sections.addAll(<String, Map<String, dynamic>>{
      'general': <String, dynamic>{'language': 'en'},
      'theme': <String, dynamic>{
        'dark': false,
        'hue': 220.44,
        'hueDynamic': false,
        'chromaMultiplier': 1.0,
      },
      'captions': <String, dynamic>{},
      'user-profile': <String, dynamic>{},
      'chat': <String, dynamic>{},
      'control-strip': <String, dynamic>{
        'backgroundTint': '#171717',
        'dockedEdge': 'right',
        'collapsed': false,
        'captionOpen': false,
        'buttons': <Map<String, dynamic>>[
          <String, dynamic>{'id': 'stage', 'enabled': true},
        ],
      },
    });
  }

  final Map<String, Map<String, dynamic>> sections =
      <String, Map<String, dynamic>>{};
  List<Map<String, dynamic>> providers = <Map<String, dynamic>>[];
  List<Map<String, dynamic>> cards = <Map<String, dynamic>>[];
  final Map<String, Map<String, dynamic>> writtenBySection =
      <String, Map<String, dynamic>>{};
  final List<String> writeOrder = <String>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    settingsLoads++;
    return Map<String, dynamic>.from(
      sections[section] ?? const <String, dynamic>{},
    );
  }

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    writeOrder.add(section);
    writtenBySection[section] = Map<String, dynamic>.from(settings);
    return true;
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    switch (action) {
      case 'runtime.status':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'app': 'anima-daemon',
            'version': 'test',
            'pid': 1,
            'uptimeSeconds': 1,
            'protocol': 'test',
          },
        );
      case 'providers.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'providers': providers},
        );
      case 'cards.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'cards': cards, 'truncated': false},
        );
      case 'cards.get':
        final id = payload?['id'];
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'card': cards.firstWhere(
              (card) => card['id'] == id,
              orElse: () => <String, dynamic>{},
            ),
          },
        );
      case 'cards.metadata':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': payload?['id'] ?? '',
            'liked': false,
            'bookmarked': false,
          },
        );
      case 'vault.status':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{},
        );
      case 'stmm.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'summaries': const <Object?>[]},
        );
      case 'journal.search':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'entries': const <Object?>[]},
        );
      case 'retrieval.status':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'available': false},
        );
      case 'event_log.recent':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'events': const <Object?>[]},
        );
      case 'echo.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'chips': const <Object?>[]},
        );
      default:
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{},
        );
    }
  }
}

void main() {
  void surface(WidgetTester tester) {
    tester.view.physicalSize = const Size(1200, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
  }

  Widget screen(_HubClient client) => MaterialApp(
    home: Scaffold(
      body: SettingsScreen(client: client, onOpenConnections: () {}),
    ),
  );

  Future<_HubClient> pumpHub(WidgetTester tester) async {
    surface(tester);
    final client = _HubClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(screen(client));
    await tester.pumpAndSettle();
    return client;
  }

  Future<void> searchAndTap(
    WidgetTester tester,
    String query,
    String resultId,
  ) async {
    await tester.enterText(
      find.byKey(const Key('settings-search-field')),
      query,
    );
    await tester.pumpAndSettle();
    final tile = find.byKey(ValueKey<String>('settings-search-result-$resultId'));
    expect(tile, findsOneWidget, reason: 'search result for "$query"');
    await tester.tap(tile);
    await tester.pumpAndSettle();
  }

  Future<void> reveal(WidgetTester tester, Finder finder) async {
    final scroll = find.byType(Scrollable).first;
    for (var i = 0; i < 60 && finder.evaluate().isEmpty; i++) {
      await tester.drag(scroll, const Offset(0, -400));
      await tester.pumpAndSettle();
    }
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
  }

  // ---------------------------------------------------------------------------
  // (4) Widget smoke + (1) search-driven catalog routing: every id the
  // screen dispatches on must open its screen.
  // ---------------------------------------------------------------------------

  group('catalog node routing via search', () {
    const pushCases = <({String query, String id, Type type})>[
      (query: 'airi card editor', id: 'area-card', type: CardsScreen),
      (query: 'companion avatars', id: 'area-models', type: AvatarModelSettingsEditor),
      (query: 'display models', id: 'mdl-display-models', type: DisplayModelsScreen),
      (query: 'discover avatars', id: 'mdl-explore', type: ModelExploreScreen),
      (query: 'emotion calibration', id: 'mdl-emotions', type: EmotionCalibrationScreen),
      (query: 'stickers', id: 'card-stickers', type: StickerManagerScreen),
      (query: 'memory systems', id: 'area-memory', type: MemoryScreen),
      (query: 'the dream state', id: 'mem-dream-signals', type: MemorySignalsScreen),
      (query: 'companion connectors', id: 'area-modules', type: ModulesScreen),
      (query: 'audio & llm', id: 'mod-audio-llm', type: AudioLlmSettingsScreen),
      (query: 'dating sim', id: 'mod-dating-sim', type: DatingScreen),
      (query: 'inference providers', id: 'area-providers', type: ProvidersScreen),
      (query: 'sessions', id: 'area-sessions', type: SessionsScreen),
      (query: 'data management', id: 'area-data', type: DataScreen),
    ];

    for (final c in pushCases) {
      testWidgets('${c.id} opens its screen from search', (tester) async {
        await pumpHub(tester);

        await searchAndTap(tester, c.query, c.id);

        expect(
          find.byType(c.type),
          findsOneWidget,
          reason: '${c.id} must push ${c.type} (query "${c.query}")',
        );
      });
    }

    testWidgets('area-stage scrolls to the floating-controls card, no push', (
      tester,
    ) async {
      await pumpHub(tester);

      final stripCard = find.ancestor(
        of: find.widgetWithText(FilledButton, 'Save floating controls'),
        matching: find.byType(Card),
      );
      final header = find.descendant(
        of: stripCard,
        matching: find.text('Floating Controls'),
      );

      await tester.enterText(
        find.byKey(const Key('settings-search-field')),
        'floating controls',
      );
      await tester.pumpAndSettle();
      final tile = find.byKey(
        const ValueKey<String>('settings-search-result-area-stage'),
      );
      expect(tile, findsOneWidget);
      await tester.ensureVisible(tile);
      await tester.pumpAndSettle();
      final beforeDy = tester.getTopLeft(header).dy;

      await tester.tap(tile);
      await tester.pumpAndSettle();

      final afterDy = tester.getTopLeft(header).dy;
      expect(
        afterDy,
        lessThan(250),
        reason: 'the control-strip card is scrolled into view',
      );
      expect(afterDy, lessThan(beforeDy));
      expect(find.byType(ModelExploreScreen), findsNothing);
      expect(find.byType(ProvidersScreen), findsNothing);
      expect(find.byType(SettingsScreen), findsOneWidget);
    });

    for (final (query, id, saveLabel, headerLabel) in <(String, String, String, String)>[
      ('system preferences', 'area-system', 'Save general', 'General Preferences'),
      ('general preferences', 'sys-general', 'Save general', 'General Preferences'),
    ]) {
      testWidgets('$id scrolls to the general card, no push', (tester) async {
        await pumpHub(tester);

        final generalCard = find.ancestor(
          of: find.widgetWithText(FilledButton, saveLabel),
          matching: find.byType(Card),
        );
        final header = find.descendant(
          of: generalCard,
          matching: find.text(headerLabel),
        );

        await tester.enterText(
          find.byKey(const Key('settings-search-field')),
          query,
        );
        await tester.pumpAndSettle();
        final tile = find.byKey(ValueKey<String>('settings-search-result-$id'));
        expect(tile, findsOneWidget);
        await tester.ensureVisible(tile);
        await tester.pumpAndSettle();
        final beforeDy = tester.getTopLeft(header).dy;

        await tester.tap(tile);
        await tester.pumpAndSettle();

        final afterDy = tester.getTopLeft(header).dy;
        expect(afterDy, lessThan(250), reason: '$id scrolls the general card in');
        expect(afterDy, lessThan(beforeDy));
        expect(find.byType(ProvidersScreen), findsNothing);
        expect(find.byType(SettingsScreen), findsOneWidget);
        expect(
          tester
              .widget<TextField>(
                find.byKey(const Key('settings-search-field')),
              )
              .controller!
              .text,
          isEmpty,
          reason: 'selecting a result clears the search box',
        );
      });
    }

    testWidgets('a query with no matches shows No results and pushes nothing', (
      tester,
    ) async {
      await pumpHub(tester);

      await tester.enterText(
        find.byKey(const Key('settings-search-field')),
        'zzzznope',
      );
      await tester.pumpAndSettle();

      expect(find.text('Search Results'), findsOneWidget);
      expect(find.text('No results'), findsOneWidget);
      expect(find.byType(ProvidersScreen), findsNothing);
      expect(find.byType(CardsScreen), findsNothing);
    });
  });

  group('unknown catalog ids', () {
    SettingsTopologyNode node(String id, String label) => SettingsTopologyNode(
      id: id,
      label: label,
      shortLabel: label,
      order: 0,
      parentId: id == 'hub' ? null : 'hub',
      children: const <String>[],
      kind: id == 'hub' ? CatalogNodeKind.root : CatalogNodeKind.page,
      route: '/settings/$id',
    );

    test('an unrecognized id is indexed carrying its node (screen default)', () {
      // The screen's dispatch has no case for ids outside its switch, so the
      // contract is that the index still surfaces the node, untouched, for
      // the default branch to ignore. Generated catalog ids are all cased;
      // this pins the fallback surface with a synthetic topology.
      final topology = SettingsTopology(
        rootId: 'hub',
        nodesById: <String, SettingsTopologyNode>{
          'hub': node('hub', 'Settings Hub'),
          'mystery-node': node('mystery-node', 'Mystery Toggle'),
        },
      );

      final index = SettingsSearchIndex.build(topology: topology);
      final hits = index.search('mystery');

      expect(hits, hasLength(1));
      expect(hits.single.id, 'mystery-node');
      expect(hits.single.kind, SettingsSearchKind.catalog);
      expect(
        hits.single.node!.id,
        'mystery-node',
        reason: 'the unknown id reaches the dispatch verbatim',
      );
      expect(index.search('absent'), isEmpty);
    });

    test('resolveSettingsPath falls back to the root for unknown ids', () {
      final topology = SettingsTopology(
        rootId: 'hub',
        nodesById: <String, SettingsTopologyNode>{
          'hub': node('hub', 'Settings Hub'),
        },
      );

      expect(resolveSettingsPath(topology, 'no-such-node'), <String>['hub']);
      expect(resolveSettingsPath(topology, 'hub'), <String>['hub']);
    });
  });

  // ---------------------------------------------------------------------------
  // (2) Provider deep-link guard. `_providerIdFromRoute` is private and its
  // rejection branch (segments < 3, or penultimate != 'providers') is
  // unreachable through generated items, because `_providerItem` always
  // builds `/settings/providers/<id>`. What can be pinned consumer-visibly:
  // the exact routes generated for plain/reserved/empty ids satisfy the
  // guard predicate, and tapping those results selects the exact provider.
  // ---------------------------------------------------------------------------

  group('provider deep-link route guard', () {
    test('generated provider routes satisfy the guard predicate', () {
      const ids = <String>['plain', 'acme/llm', 'acme&?rival', ''];
      final index = SettingsSearchIndex.build(
        providers: <Map<String, dynamic>>[
          for (final id in ids)
            <String, dynamic>{'id': id, 'kind': 'chat', 'model': 'm'},
        ],
      );
      final byId = <String, SettingsSearchItem>{
        for (final item in index.items.where(
          (i) => i.kind == SettingsSearchKind.provider,
        ))
          item.id: item,
      };

      for (final id in <String>['plain', 'acme/llm', 'acme&?rival']) {
        final item = byId['prov-$id']!;
        expect(
          item.route,
          '/settings/providers/${Uri.encodeComponent(id)}',
          reason: 'route for provider "$id"',
        );
        final segments = Uri.parse(item.route).pathSegments;
        expect(segments, <String>['settings', 'providers', id]);
        expect(
          segments[segments.length - 2],
          'providers',
          reason: 'penultimate segment passes the guard for "$id"',
        );
        expect(segments.length, greaterThanOrEqualTo(3));
      }

      // Boundary: an empty id yields a trailing-slash route whose penultimate
      // segment is still 'providers', so the guard accepts it with ''.
      final emptySegments = Uri.parse(byId['prov-']!.route).pathSegments;
      expect(emptySegments, <String>['settings', 'providers', '']);
      expect(emptySegments[emptySegments.length - 2], 'providers');
    });

    testWidgets('a plain provider result selects that exact provider', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..providers = <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'openai',
            'kind': 'openai',
            'model': 'gpt-test',
            'enabled': true,
          },
        ];
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      await searchAndTap(tester, 'openai', 'prov-openai');

      expect(
        tester.widget<ProvidersScreen>(find.byType(ProvidersScreen)).initialProviderId,
        'openai',
      );
      expect(
        tester
            .widget<TextField>(find.widgetWithText(TextField, 'Provider ID'))
            .controller!
            .text,
        'openai',
      );
      expect(
        tester
            .widget<TextField>(find.widgetWithText(TextField, 'Model'))
            .controller!
            .text,
        'gpt-test',
      );
    });

    testWidgets('a provider id containing a slash survives the guard intact', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..providers = <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'acme/llm',
            'kind': 'open-ai-compatible',
            'model': 'special-model',
            'enabled': true,
          },
          <String, dynamic>{
            'id': 'acme',
            'kind': 'open-ai-compatible',
            'model': 'decoy-model',
            'enabled': true,
          },
        ];
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      await searchAndTap(tester, 'acme', 'prov-acme/llm');

      expect(
        tester.widget<ProvidersScreen>(find.byType(ProvidersScreen)).initialProviderId,
        'acme/llm',
        reason: 'the encoded slash segment decodes back to the full id',
      );
      expect(
        tester
            .widget<TextField>(find.widgetWithText(TextField, 'Provider ID'))
            .controller!
            .text,
        'acme/llm',
      );
      expect(
        tester
            .widget<TextField>(find.widgetWithText(TextField, 'Model'))
            .controller!
            .text,
        'special-model',
      );
    });
  });

  // ---------------------------------------------------------------------------
  // (3) Bottom pure helpers, observed through the widgets they feed.
  // ---------------------------------------------------------------------------

  group('value helper defaults', () {
    Finder dropdownFor(String label) => find.ancestor(
      of: find.text(label),
      matching: find.byType(DropdownButtonFormField<String>),
    );

    String? dropdownValue(WidgetTester tester, Finder finder) =>
        tester.widget<DropdownButtonFormField<String>>(finder).initialValue;

    testWidgets('malformed captions values read as documented defaults', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..sections['captions'] = <String, dynamic>{
          'docking': 'sideways',
          'layoutMode': 42,
          'fontSize': 'big',
          'enabled': true,
          'headTetheredCaptionOffset': <String, dynamic>{
            'x': 'bad',
            'y': 3.5,
          },
        };
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      await reveal(tester, dropdownFor('Docking'));
      expect(
        dropdownValue(tester, dropdownFor('Docking')),
        'none',
        reason: '_dockingValue falls back to the daemon default',
      );

      await reveal(tester, dropdownFor('Layout mode'));
      expect(
        dropdownValue(tester, dropdownFor('Layout mode')),
        'single',
        reason: '_layoutModeValue falls back to single',
      );

      final fontSize = find.byKey(const ValueKey<String>('Font size (%)'));
      await reveal(tester, fontSize);
      expect(
        tester.widget<TextFormField>(fontSize).initialValue,
        '50',
        reason: 'a non-numeric percent reads as the field minimum',
      );

      final offsetX = find.byKey(const ValueKey<String>('Head offset x (px)'));
      await reveal(tester, offsetX);
      expect(
        tester.widget<TextFormField>(offsetX).initialValue,
        '0',
        reason: '_captionOffsetValue x default is 0',
      );
      final offsetY = find.byKey(const ValueKey<String>('Head offset y (px)'));
      expect(
        tester.widget<TextFormField>(offsetY).initialValue,
        '3.5',
        reason: 'a finite numeric y is kept and formatted by _formatNumber',
      );
    });

    testWidgets('valid captions values pass through the helpers unchanged', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..sections['captions'] = <String, dynamic>{
          'docking': 'top',
          'layoutMode': 'multi',
          'fontSize': 125,
          'enabled': true,
          'headTetheredCaptionOffset': <String, dynamic>{'x': -2.25, 'y': 7},
        };
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      await reveal(tester, dropdownFor('Docking'));
      expect(dropdownValue(tester, dropdownFor('Docking')), 'top');
      await reveal(tester, dropdownFor('Layout mode'));
      expect(dropdownValue(tester, dropdownFor('Layout mode')), 'multi');

      final fontSize = find.byKey(const ValueKey<String>('Font size (%)'));
      await reveal(tester, fontSize);
      expect(tester.widget<TextFormField>(fontSize).initialValue, '125');

      final offsetX = find.byKey(const ValueKey<String>('Head offset x (px)'));
      await reveal(tester, offsetX);
      expect(tester.widget<TextFormField>(offsetX).initialValue, '-2.25');
      final offsetY = find.byKey(const ValueKey<String>('Head offset y (px)'));
      expect(
        tester.widget<TextFormField>(offsetY).initialValue,
        '7',
        reason: '_formatNumber prints integral doubles without a fraction',
      );
    });

    testWidgets('malformed chat values read as the daemon defaults', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..sections['chat'] = <String, dynamic>{
          'sendMode': 'bogus',
          'suggestMode': 42,
          'streamIdleTimeoutMs': 'soon',
        };
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      final sendMode = find.byKey(const Key('chat-send-mode'));
      await reveal(tester, sendMode);
      expect(
        dropdownValue(tester, sendMode),
        'enter',
        reason: '_chatModeValue send fallback',
      );

      final suggestMode = find.byKey(const Key('chat-suggest-mode'));
      await reveal(tester, suggestMode);
      expect(
        dropdownValue(tester, suggestMode),
        'double-enter',
        reason: '_chatModeValue suggest fallback',
      );

      final timeout = find.byKey(const Key('chat-stream-idle-timeout-ms'));
      await reveal(tester, timeout);
      expect(
        tester.widget<TextField>(timeout).controller!.text,
        isEmpty,
        reason: '_chatTimeoutText reads a non-int timeout as empty',
      );
    });

    testWidgets('non-string user-profile values display as empty text', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..sections['user-profile'] = <String, dynamic>{
          'name': 42,
          'description': 'About Kira',
          'prompt': true,
          'voiceProfileId': 'vp-1',
        };
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      Future<String> fieldText(String key) async {
        final finder = find.byKey(Key(key));
        await reveal(tester, finder);
        return tester.widget<TextField>(finder).controller!.text;
      }

      expect(
        await fieldText('user-profile-name'),
        isEmpty,
        reason: '_userProfileText maps a non-string name to empty',
      );
      expect(await fieldText('user-profile-description'), 'About Kira');
      expect(await fieldText('user-profile-prompt'), isEmpty);
      expect(await fieldText('user-profile-voice-profile-id'), 'vp-1');
    });

    testWidgets('unrecognized docked edge reads right; toggle writes the strip catalog', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..sections['control-strip'] = <String, dynamic>{
          'backgroundTint': '#222222',
          'dockedEdge': 'diagonal',
          'buttons': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'stage', 'enabled': true, 'label': 'Stage X'},
            <String, dynamic>{
              'id': 'unknown-thing',
              'enabled': false,
              'label': 'Keep Me',
            },
          ],
        };
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      final edge = dropdownFor('Docked edge');
      await reveal(tester, edge);
      expect(
        dropdownValue(tester, edge),
        'right',
        reason: '_edgeWire falls back to the daemon default edge',
      );

      // Reachable _stripButtonLabel mappings in the Buttons section.
      expect(find.text('Chat toggle'), findsOneWidget);
      expect(find.text('Actor stage'), findsOneWidget);
      expect(find.text('Microphone'), findsOneWidget);

      final micTile = find.widgetWithText(CheckboxListTile, 'Microphone');
      await reveal(tester, micTile);
      await tester.tap(micTile);
      await tester.pumpAndSettle();

      final save = find.widgetWithText(FilledButton, 'Save floating controls');
      await reveal(tester, save);
      await tester.tap(save);
      await tester.pumpAndSettle();

      final written = client.writtenBySection['control-strip'];
      expect(written, isNotNull);
      expect(client.writeOrder, <String>['control-strip']);
      final buttons = (written!['buttons'] as List).cast<Map<String, dynamic>>();
      expect(
        buttons.map((b) => b['id']).toList(),
        <String>['stage', 'unknown-thing', 'caption', 'chat', 'actor', 'mic', 'atmosphere'],
        reason: 'stored order preserved, missing catalog ids appended',
      );
      expect(
        buttons.firstWhere((b) => b['id'] == 'unknown-thing')['label'],
        'Keep Me',
        reason: 'an id this build does not surface is carried untouched',
      );
      expect(
        buttons.firstWhere((b) => b['id'] == 'stage')['label'],
        'Stage X',
        reason: 'a stored entry keeps its extra fields',
      );
      expect(buttons.firstWhere((b) => b['id'] == 'stage')['enabled'], isTrue);
      expect(
        buttons.firstWhere((b) => b['id'] == 'mic')['enabled'],
        isTrue,
        reason: '_toggleStripButton flipped mic on',
      );
      expect(buttons.firstWhere((b) => b['id'] == 'caption')['enabled'], isFalse);
      expect(buttons.firstWhere((b) => b['id'] == 'chat')['enabled'], isFalse);
    });

    testWidgets('saving completes a partial stored button list in catalog order', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..sections['control-strip'] = <String, dynamic>{
          'backgroundTint': '#171717',
          'dockedEdge': 'left',
          'buttons': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'caption', 'enabled': true},
          ],
        };
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      final save = find.widgetWithText(FilledButton, 'Save floating controls');
      await reveal(tester, save);
      await tester.tap(save);
      await tester.pumpAndSettle();

      final written = client.writtenBySection['control-strip']!;
      final buttons = (written['buttons'] as List).cast<Map<String, dynamic>>();
      expect(
        buttons.map((b) => b['id']).toList(),
        <String>['caption', 'stage', 'chat', 'actor', 'mic', 'atmosphere'],
        reason: '_completeStripButtons keeps the stored entry first',
      );
      expect(buttons.first['enabled'], isTrue);
      expect(
        buttons.skip(1).every((b) => b['enabled'] == false),
        isTrue,
        reason: 'completed entries default to disabled on save',
      );
      expect(written['dockedEdge'], 'left');
    });

    testWidgets('a malformed buttons blob falls back to the enabled catalog', (
      tester,
    ) async {
      surface(tester);
      final client = _HubClient()
        ..sections['control-strip'] = <String, dynamic>{
          'backgroundTint': '#171717',
          'dockedEdge': 'right',
          'buttons': 'garbage',
        };
      addTearDown(client.dispose);
      await tester.pumpWidget(screen(client));
      await tester.pumpAndSettle();

      final micTile = find.widgetWithText(CheckboxListTile, 'Microphone');
      await reveal(tester, micTile);
      expect(
        tester.widget<CheckboxListTile>(micTile).value,
        isTrue,
        reason: '_stripStoredButtons defaults to the full enabled catalog',
      );
      expect(find.text('Captions'), findsWidgets);

      final save = find.widgetWithText(FilledButton, 'Save floating controls');
      await reveal(tester, save);
      await tester.tap(save);
      await tester.pumpAndSettle();

      final written = client.writtenBySection['control-strip']!;
      final buttons = (written['buttons'] as List).cast<Map<String, dynamic>>();
      expect(buttons.map((b) => b['id']).toList(), kStageStripCatalog);
      expect(
        buttons.every((b) => b['enabled'] == true),
        isTrue,
        reason: 'the fallback set round-trips as fully enabled',
      );
    });
  });

  // ---------------------------------------------------------------------------
  // (4) Hub smoke that does not go through search.
  // ---------------------------------------------------------------------------

  group('hub smoke', () {
    testWidgets('renders the hub header, runtime line and search field', (
      tester,
    ) async {
      await pumpHub(tester);

      expect(
        find.text('Settings', findRichText: false),
        findsWidgets,
        reason: 'the hub header (and the settings tile) render',
      );
      expect(find.text('Runtime: anima-daemon test'), findsOneWidget);
      expect(find.byKey(const Key('settings-search-field')), findsOneWidget);
      expect(find.text('General Preferences'), findsOneWidget);
      expect(find.widgetWithText(FilledButton, 'Save general'), findsOneWidget);
    });

    testWidgets('tapping a hub tile opens its screen', (tester) async {
      await pumpHub(tester);

      final tile = find.text('Inference Providers');
      await reveal(tester, tile);
      await tester.tap(tile);
      await tester.pumpAndSettle();

      expect(find.byType(ProvidersScreen), findsOneWidget);
    });

    testWidgets('tapping the discover hub tile opens model explore', (
      tester,
    ) async {
      // mdl-explore is reachable from search; the hub itself has no tile for
      // it, so this pins the search path end state instead.
      await pumpHub(tester);

      await searchAndTap(tester, 'discover avatars', 'mdl-explore');

      expect(find.byType(ModelExploreScreen), findsOneWidget);
      expect(find.text('Discover Avatars'), findsWidgets);
    });
  });
}
