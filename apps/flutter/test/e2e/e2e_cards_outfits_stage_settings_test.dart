// SPDX-License-Identifier: MIT

// Real cross-screen stateful Flutter E2E journeys backed by MockDaemonServer:
// - Journey 4: Character Cards CRUD + Outfits + Active Selection -> Stage Sync
// - Journey 5: Settings Catalog, Search, Partial Merge & Live settings.changed
// - Journey 6: Stage Screen + Control Strip + Model Customizer + Live Events

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/cards/cards_screen.dart';
import 'package:anima_control/features/models/display_models_screen.dart';
import 'package:anima_control/features/models/model_customizer_screen.dart';
import 'package:anima_control/features/settings/settings_screen.dart';
import 'package:anima_control/features/stage/presence_status_chip.dart';
import 'package:anima_control/legacy/captions/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pumpMicrotasks(
  WidgetTester tester, {
  int steps = 6,
  Duration step = const Duration(milliseconds: 20),
}) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 10)),
  );
  for (var i = 0; i < steps; i++) {
    await tester.pump(step);
  }
}

Future<void> _unmountCleanly(WidgetTester tester) async {
  await tester.pumpWidget(const SizedBox.shrink());
  await _pumpMicrotasks(tester, steps: 4);
}

Finder _verticalScrollable({Finder? within}) {
  final predicate = find.byWidgetPredicate(
    (widget) =>
        widget is Scrollable && widget.axisDirection == AxisDirection.down,
  );
  if (within != null) {
    return find.descendant(of: within, matching: predicate).first;
  }
  return predicate.last;
}

Future<void> _tapVisible(
  WidgetTester tester,
  Finder finder, {
  double scrollDelta = 300,
  Finder? scrollable,
}) async {
  if (finder.evaluate().isEmpty) {
    final targetScrollable = scrollable ?? _verticalScrollable();
    if (targetScrollable.evaluate().isNotEmpty) {
      await tester.scrollUntilVisible(
        finder,
        scrollDelta,
        scrollable: targetScrollable,
      );
    }
  }
  await Scrollable.ensureVisible(
    tester.element(finder),
    alignment: 0.5,
  );
  await tester.pump();
  await tester.tap(finder);
  await _pumpMicrotasks(tester);
}

Future<void> _enterVisibleText(
  WidgetTester tester,
  Finder finder,
  String text, {
  double scrollDelta = 300,
  Finder? scrollable,
}) async {
  if (finder.evaluate().isEmpty) {
    final targetScrollable = scrollable ?? _verticalScrollable();
    if (targetScrollable.evaluate().isNotEmpty) {
      await tester.scrollUntilVisible(
        finder,
        scrollDelta,
        scrollable: targetScrollable,
      );
    }
  }
  await Scrollable.ensureVisible(
    tester.element(finder),
    alignment: 0.5,
  );
  await tester.pump();
  await tester.enterText(finder, text);
  await _pumpMicrotasks(tester, steps: 3);
}

void _stubAudioPlatformChannels() {
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(
    const MethodChannel('com.llfbandit.record/messages'),
    (call) async => null,
  );
  messenger.setMockStreamHandler(
    const EventChannel('xyz.luan/audioplayers.global/events'),
    MockStreamHandler.inline(
      onListen: (args, events) {},
      onCancel: (args) {},
    ),
  );
  addTearDown(() {
    messenger.setMockMethodCallHandler(
      const MethodChannel('com.llfbandit.record/messages'),
      null,
    );
    messenger.setMockStreamHandler(
      const EventChannel('xyz.luan/audioplayers.global/events'),
      null,
    );
  });
}

Future<void> _setDesktopViewport(WidgetTester tester) async {
  tester.view.physicalSize = const Size(1280, 960);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

Directory _createTempDir() {
  final dir = Directory.systemTemp.createTempSync('anima_e2e_stage_');
  addTearDown(() {
    if (dir.existsSync()) {
      dir.deleteSync(recursive: true);
    }
  });
  return dir;
}

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester, {
  bool allowActions = true,
}) async {
  final pair = await tester.runAsync(
    () => createConnectedMockClient(allowActions: allowActions),
  );
  addTearDown(() async {
    pair!.client.dispose();
  });
  return pair!;
}

void main() {
  setUp(_stubAudioPlatformChannels);

  group(
    'E2E Journey 4: Character Cards CRUD + Outfits + Active Selection -> Stage Sync',
    () {
      testWidgets(
        'CardsScreen creates, updates, selects outfits, imports a card, and '
        'active card selection syncs across NavigationShell -> StageScreen',
        (WidgetTester tester) async {
          await _setDesktopViewport(tester);
          final tempDir = _createTempDir();
          final (:client, :server) = await _connectMock(tester);

          final scenesLoaded = Completer<void>();
          await tester.pumpWidget(
            MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: NavigationShell(
                client: client,
                sceneStorageDirectory: tempDir,
                sceneLibraryLoader: (store) async {
                  await tester.runAsync(store.load);
                  if (!scenesLoaded.isCompleted) scenesLoaded.complete();
                },
              ),
            ),
          );
          await scenesLoaded.future;
          await _pumpMicrotasks(tester, steps: 8);

          // Navigate: Settings -> AIRI Card Editor (CardsScreen).
          await tester.tap(find.text('Settings'));
          await _pumpMicrotasks(tester, steps: 8);
          await _tapVisible(tester, find.text('AIRI Card Editor'));
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.byType(CardsScreen), findsOneWidget);

          // 1. Create a card with two outfits.
          final cardDoc = <String, dynamic>{
            'spec': 'chara_card_v3',
            'name': 'Neko Alpha',
            'data': <String, dynamic>{
              'name': 'Neko Alpha',
              'description': 'Initial starlight companion',
              'extensions': <String, dynamic>{
                'airi': <String, dynamic>{
                  'outfits': <Map<String, dynamic>>[
                    <String, dynamic>{
                      'id': 'casual',
                      'name': 'Casual Wear',
                      'type': 'mesh',
                      'defaultEnabled': true,
                    },
                    <String, dynamic>{
                      'id': 'formal',
                      'name': 'Formal Gown',
                      'type': 'mesh',
                      'defaultEnabled': false,
                    },
                  ],
                },
              },
            },
          };

          await _enterVisibleText(
            tester,
            find.widgetWithText(TextField, 'Name').first,
            'Neko Alpha',
          );
          await _enterVisibleText(
            tester,
            find.widgetWithText(TextField, 'Card JSON document').first,
            jsonEncode(cardDoc),
          );
          await _tapVisible(tester, find.widgetWithText(FilledButton, 'Create'));
          await _pumpMicrotasks(tester, steps: 10);

          final createdCards = await tester.runAsync(client.cardsList);
          expect(createdCards, hasLength(1));
          final nekoId = createdCards!.single['id'] as String;
          expect(createdCards.single['name'], 'Neko Alpha');
          expect(
            find.byKey(ValueKey<String>('card-detail-$nekoId')),
            findsOneWidget,
          );

          // 2. Update typed fields on the opened card detail and Save.
          final detailFinder = find.byKey(
            ValueKey<String>('card-detail-$nekoId'),
          );
          await _enterVisibleText(
            tester,
            find.descendant(
              of: detailFinder,
              matching: find.widgetWithText(TextField, 'description'),
            ),
            'Updated celestial companion',
          );
          await _enterVisibleText(
            tester,
            find.descendant(
              of: detailFinder,
              matching: find.widgetWithText(TextField, 'temperature'),
            ),
            '0.7',
          );
          await _tapVisible(
            tester,
            find.descendant(
              of: detailFinder,
              matching: find.widgetWithText(FilledButton, 'Save'),
            ),
          );
          await _pumpMicrotasks(tester, steps: 10);

          expect(
            server.recordedCalls.any(
              (c) => c.action == 'cards.update' && c.payload['id'] == nekoId,
            ),
            isTrue,
          );
          final updatedDoc = await tester.runAsync(() => client.cardsGet(nekoId));
          final updatedData = updatedDoc!['data'] as Map<String, dynamic>;
          expect(updatedData['description'], 'Updated celestial companion');
          final airiExt =
              (updatedData['extensions'] as Map<String, dynamic>)['airi']
                  as Map<String, dynamic>;
          expect(
            ((airiExt['generation'] as Map<String, dynamic>)['known']
                as Map<String, dynamic>)['temperature'],
            0.7,
          );

          // 3. Toggle Liked metadata & select the 'formal' outfit (cards.outfits.set).
          await _tapVisible(
            tester,
            find.descendant(
              of: detailFinder,
              matching: find.text('Liked'),
            ),
          );
          await _pumpMicrotasks(tester, steps: 6);
          final meta = await tester.runAsync(() => client.cardsMetadata(nekoId));
          expect(meta!.liked, isTrue);

          await _tapVisible(tester, find.byKey(const ValueKey<String>('outfit-formal')));
          await _pumpMicrotasks(tester, steps: 8);

          expect(
            server.recordedCalls.any(
              (c) => c.action == 'cards.outfits.set' && c.payload['id'] == nekoId,
            ),
            isTrue,
          );
          // Scroll CardsScreen's ListView back to top to inspect the status line.
          final cardsScrollableState = tester.state<ScrollableState>(
            _verticalScrollable(within: find.byType(CardsScreen)),
          );
          cardsScrollableState.position.jumpTo(0);
          await _pumpMicrotasks(tester);
          expect(find.text('Selected outfit "formal"'), findsOneWidget);

          final docAfterOutfit = await tester.runAsync(
            () => client.cardsGet(nekoId),
          );
          final outfitsAfter =
              (((docAfterOutfit!['data'] as Map<String, dynamic>)['extensions']
                      as Map<String, dynamic>)['airi']
                  as Map<String, dynamic>)['outfits'] as List<dynamic>;
          final formalOutfit = outfitsAfter
              .cast<Map<String, dynamic>>()
              .firstWhere((o) => o['id'] == 'formal');
          final casualOutfit = outfitsAfter
              .cast<Map<String, dynamic>>()
              .firstWhere((o) => o['id'] == 'casual');
          expect(formalOutfit['defaultEnabled'], isTrue);
          expect(casualOutfit['defaultEnabled'], isFalse);

          // 4. Import a second card via JSON.
          final importPayload = jsonEncode(<String, dynamic>{
            'spec': 'chara_card_v3',
            'data': <String, dynamic>{
              'name': 'Luna Import',
              'description': 'Imported moonlit companion',
            },
          });
          await _enterVisibleText(
            tester,
            find.widgetWithText(TextField, 'Card JSON (object or envelope)'),
            importPayload,
            scrollDelta: -300,
          );
          await _tapVisible(
            tester,
            find.widgetWithText(FilledButton, 'Import'),
            scrollDelta: -300,
          );
          await _pumpMicrotasks(tester, steps: 10);

          final allCards = await tester.runAsync(client.cardsList);
          expect(allCards, hasLength(2));
          final lunaCard = allCards!.firstWhere(
            (c) => c['name'] == 'Luna Import',
          );
          final lunaId = lunaCard['id'] as String;
          expect(find.text('Luna Import'), findsOneWidget);

          // 5. Return to NavigationShell -> Stage tab and select Luna Import as
          // active card; verify settings/cards persistence and StageScreen sync.
          await tester.pageBack();
          await _pumpMicrotasks(tester, steps: 6);
          await tester.tap(find.text('Stage'));
          await _pumpMicrotasks(tester, steps: 10);

          final stageCardDropdown = find.descendant(
            of: find.byType(NavigationShell),
            matching: find.byWidgetPredicate(
              (w) => w is DropdownButton<String?> && w.hint is Text,
            ),
          );
          await tester.tap(stageCardDropdown.last);
          await _pumpMicrotasks(tester);
          await tester.tap(find.text('Luna Import').last);
          await _pumpMicrotasks(tester, steps: 8);

          final cardsSettings = await tester.runAsync(
            () => client.settingsGet('cards'),
          );
          expect(cardsSettings!['activeCardId'], lunaId);
          expect(
            tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
            lunaId,
          );

          // Navigate away to Control and back to Stage: active card stays synced.
          await tester.tap(find.text('Control'));
          await _pumpMicrotasks(tester, steps: 6);
          await tester.tap(find.text('Stage'));
          await _pumpMicrotasks(tester, steps: 8);
          expect(
            tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
            lunaId,
          );
          expect(tester.takeException(), isNull);

          await _unmountCleanly(tester);
        },
      );
    },
  );

  group(
    'E2E Journey 5: Settings Catalog, Search, Partial Merge & Live settings.changed',
    () {
      testWidgets(
        'SettingsScreen searches catalog/cards/providers, saves theme/captions/chat '
        'preserving sibling keys, and reloads clean sections on settings.changed '
        'without clobbering dirty drafts',
        (WidgetTester tester) async {
          await _setDesktopViewport(tester);
          final (:client, :server) = await _connectMock(tester);

          // Seed sibling keys in daemon settings and a searchable card.
          await tester.runAsync(() async {
            await client.settingsSet('theme', <String, dynamic>{
              'dark': true,
              'hue': 220.44,
              'hueDynamic': false,
              'chromaMultiplier': 1.0,
              'customThemeSibling': 'preserve-theme-sibling',
            });
            await client.settingsSet('captions', <String, dynamic>{
              'enabled': true,
              'docking': 'bottom',
              'fontSize': 100.0,
              'customCaptionSibling': 'preserve-caption-sibling',
            });
            await client.settingsSet('chat', <String, dynamic>{
              'sendMode': 'enter',
              'suggestMode': 'double-enter',
              'streamIdleTimeoutMs': 15000,
              'customChatSibling': 'preserve-chat-sibling',
            });
            await client.cardsCreate(
              name: 'Searchable Nova',
              document: const <String, dynamic>{'name': 'Searchable Nova'},
            );
          });

          await tester.pumpWidget(
            MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: Scaffold(
                body: SettingsScreen(
                  client: client,
                  onOpenConnections: () {},
                ),
              ),
            ),
          );
          await _pumpMicrotasks(tester, steps: 10);

          // 1. Catalog search covers catalog nodes, providers, and cards.
          final searchField = find.byKey(const Key('settings-search-field'));
          await tester.tap(searchField);
          await _pumpMicrotasks(tester);
          await tester.enterText(searchField, 'Display Models');
          await _pumpMicrotasks(tester);
          expect(
            find.byKey(
              const ValueKey<String>(
                'settings-search-result-mdl-display-models',
              ),
            ),
            findsOneWidget,
          );

          await tester.enterText(searchField, 'Searchable Nova');
          await _pumpMicrotasks(tester);
          expect(
            find.widgetWithText(ListTile, 'Searchable Nova'),
            findsOneWidget,
          );

          await tester.enterText(searchField, 'openai');
          await _pumpMicrotasks(tester);
          expect(
            find.byKey(const ValueKey<String>('settings-search-result-prov-openai')),
            findsOneWidget,
          );

          await tester.enterText(searchField, '');
          await _pumpMicrotasks(tester);

          // 2. Edit Theme and Save -> verify partial merge preserves sibling key.
          await _tapVisible(
            tester,
            find.byKey(const ValueKey<String>('theme-swatch-warm-crimson')),
          );
          await _tapVisible(
            tester,
            find.widgetWithText(FilledButton, 'Save theme'),
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.text('Theme settings saved.'), findsOneWidget);

          final savedTheme = await tester.runAsync(
            () => client.settingsGet('theme'),
          );
          expect(savedTheme!['hue'], 17.58);
          expect(savedTheme['hueDynamic'], isFalse);
          expect(savedTheme['customThemeSibling'], 'preserve-theme-sibling');

          // 3. Edit Captions and Save -> verify partial merge preserves sibling key.
          await _enterVisibleText(
            tester,
            find.byKey(const ValueKey<String>('Font size (%)')),
            '125',
          );
          await _tapVisible(
            tester,
            find.widgetWithText(FilledButton, 'Save captions'),
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.text('Captions settings saved.'), findsOneWidget);

          final savedCaptions = await tester.runAsync(
            () => client.settingsGet('captions'),
          );
          expect(savedCaptions!['fontSize'], 125.0);
          expect(
            savedCaptions['customCaptionSibling'],
            'preserve-caption-sibling',
          );

          // 4. Edit Chat and Save -> verify partial merge preserves sibling key.
          await _enterVisibleText(
            tester,
            find.byKey(const Key('chat-stream-idle-timeout-ms')),
            '25000',
          );
          await _tapVisible(
            tester,
            find.widgetWithText(FilledButton, 'Save chat'),
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.text('Chat settings saved.'), findsOneWidget);

          final savedChat = await tester.runAsync(
            () => client.settingsGet('chat'),
          );
          expect(savedChat!['streamIdleTimeoutMs'], 25000);
          expect(savedChat['customChatSibling'], 'preserve-chat-sibling');

          // 5. Make User Profile DIRTY (unsaved), keep General CLEAN, then push
          // external updates for BOTH sections to trigger settings.changed.
          await _enterVisibleText(
            tester,
            find.byKey(const Key('user-profile-name')),
            'Unsaved Local Draft',
          );

          await tester.runAsync(() async {
            await client.settingsSet('general', <String, dynamic>{
              'language': 'ja',
            });
            await client.settingsSet('user-profile', <String, dynamic>{
              'name': 'External Daemon Write',
            });
            // Let settings.changed-triggered _loadSections() RPCs complete
            // before interacting with Save.
            await Future<void>.delayed(const Duration(milliseconds: 30));
          });
          await _pumpMicrotasks(tester, steps: 10);

          // Clean section ('general') reloaded to 'ja'.
          final languageField = tester.widget<TextField>(
            find.widgetWithText(TextField, 'Language code'),
          );
          expect(languageField.controller?.text, 'ja');

          // Dirty section ('user-profile') kept its local unsaved draft.
          final profileField = tester.widget<TextField>(
            find.byKey(const Key('user-profile-name')),
          );
          expect(profileField.controller?.text, 'Unsaved Local Draft');

          // Saving the dirty draft commits it cleanly.
          await _tapVisible(
            tester,
            find.widgetWithText(FilledButton, 'Save user profile'),
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.text('User Profile settings saved.'), findsOneWidget);
          final savedProfile = await tester.runAsync(
            () => client.settingsGet('user-profile'),
          );
          expect(savedProfile!['name'], 'Unsaved Local Draft');
          expect(tester.takeException(), isNull);

          await _unmountCleanly(tester);
        },
      );
    },
  );

  group(
    'E2E Journey 6: Stage Screen + Control Strip + Model Customizer + Live Events',
    () {
      testWidgets(
        'StageScreen & NavigationShell handle presence.changed, status.changed, '
        'emotion.tag, control_strip.dispatch, and DisplayModelsScreen -> '
        'ModelCustomizerScreen edits persist cleanly',
        (WidgetTester tester) async {
          await _setDesktopViewport(tester);
          final tempDir = _createTempDir();
          final (:client, :server) = await _connectMock(tester);

          // Seed stage-model catalog metadata for 'vrm-default' (matching
          // MockDaemonServer's display-model.list entry).
          await tester.runAsync(() async {
            await client.settingsSet('stage-model', <String, dynamic>{
              'modelId': 'vrm-default',
              'catalog': <Map<String, dynamic>>[
                <String, dynamic>{
                  'id': 'vrm-default',
                  'name': 'Default VRM',
                  'format': 'vrm',
                  'expressionCapabilities': <Map<String, dynamic>>[
                    <String, dynamic>{
                      'rawKey': 'happy',
                      'label': 'Happy',
                      'usable': true,
                    },
                    <String, dynamic>{
                      'rawKey': 'sad',
                      'label': 'Sad',
                      'usable': true,
                    },
                  ],
                  'motionCapabilities': <Map<String, dynamic>>[
                    <String, dynamic>{
                      'rawKey': 'wave',
                      'label': 'Wave',
                      'usable': true,
                    },
                  ],
                  'outfits': <Map<String, dynamic>>[],
                },
              ],
            });
          });

          final scenesLoaded = Completer<void>();
          await tester.pumpWidget(
            MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: NavigationShell(
                client: client,
                sceneStorageDirectory: tempDir,
                sceneLibraryLoader: (store) async {
                  await tester.runAsync(store.load);
                  if (!scenesLoaded.isCompleted) scenesLoaded.complete();
                },
              ),
            ),
          );
          await scenesLoaded.future;
          await _pumpMicrotasks(tester, steps: 8);

          // Open Stage tab in NavigationShell.
          await tester.tap(find.text('Stage'));
          await _pumpMicrotasks(tester, steps: 10);
          expect(find.byType(StageScreen), findsOneWidget);
          expect(find.byType(PresenceStatusChip), findsOneWidget);

          // 1. Emit presence.changed and status.changed -> verify PresenceStatusChip renders them.
          expect(
            server.emitEvent('presence.changed', <String, dynamic>{
              'subject': 'companion',
              'state': 'attentive',
            }),
            isTrue,
          );
          expect(
            server.emitEvent('status.changed', <String, dynamic>{
              'core_available': true,
              'store_available': true,
              'store_health': 'ok',
            }),
            isTrue,
          );
          await _pumpMicrotasks(tester, steps: 6);

          expect(find.text('companion: attentive'), findsOneWidget);
          expect(
            find.text('Core: true, store: true, health: ok'),
            findsOneWidget,
          );

          // 2. Exercise control-strip dispatch: tap 'stage' button -> control_strip.dispatch
          // and tap 'caption' button -> enables captions and renders streamed token.delta.
          await tester.tap(find.byTooltip('stage'));
          await _pumpMicrotasks(tester, steps: 8);
          expect(
            server.recordedCalls.any(
              (c) =>
                  c.action == 'control_strip.dispatch' &&
                  c.payload['action'] == 'stage',
            ),
            isTrue,
          );
          final stageWindowSettings = await tester.runAsync(
            () => client.settingsGet('stage-window'),
          );
          // Default seeded stage-window.visible was true -> toggled to false.
          expect(stageWindowSettings!['visible'], isFalse);

          // Captions default to visible (bottom); tapping 'caption' hides them
          // (docking: 'none'), and tapping again restores them (docking: 'bottom').
          await tester.tap(find.byTooltip('caption'));
          await _pumpMicrotasks(tester, steps: 8);
          final hiddenCaptions = await tester.runAsync(
            () => client.settingsGet('captions'),
          );
          expect(hiddenCaptions!['docking'], 'none');
          expect(find.byType(StageCaptionOverlay), findsNothing);

          await tester.tap(find.byTooltip('caption'));
          await _pumpMicrotasks(tester, steps: 8);
          final restoredCaptions = await tester.runAsync(
            () => client.settingsGet('captions'),
          );
          expect(restoredCaptions!['docking'], 'bottom');
          expect(restoredCaptions['enabled'], isTrue);

          // Bind the active session first (on an already-bound session,
          // streamed token.delta frames drive StageCaptionOverlay directly).
          server.emitEvent('token.delta', <String, dynamic>{
            'session_id': 'stage-caption-sess',
            'message_id': 'stage-msg-0',
            'delta': '',
            'index': 0,
            'final': true,
            'reason': 'complete',
          });
          await _pumpMicrotasks(tester, steps: 4);

          expect(
            server.emitEvent('token.delta', <String, dynamic>{
              'session_id': 'stage-caption-sess',
              'message_id': 'stage-msg-1',
              'delta': 'Stage caption live!',
              'index': 0,
              'final': true,
              'reason': 'complete',
            }),
            isTrue,
          );
          await _pumpMicrotasks(tester, steps: 6);
          expect(find.byType(StageCaptionOverlay), findsOneWidget);
          expect(find.text('Stage caption live!'), findsOneWidget);

          // 3. Emit live emotion.tag cues and verify StageRenderState applies them
          // and drops stale lower-seq replays.
          final renderState = tester.widget<StageScreen>(find.byType(StageScreen)).render!;
          expect(
            server.emitEvent('emotion.tag', <String, dynamic>{
              'actor_id': 'character-default',
              'kind': 'emotion',
              'tag': 'joy',
              'intensity': 0.9,
              'seq': 500,
            }),
            isTrue,
          );
          await _pumpMicrotasks(tester);
          expect(renderState.cue?.tag, 'joy');
          expect(renderState.cue?.kind, 'emotion');
          expect(renderState.cueChannel, StageCueChannel.emotion);

          // Lower-seq stale cue is dropped.
          server.emitEvent('emotion.tag', <String, dynamic>{
            'actor_id': 'character-default',
            'kind': 'emotion',
            'tag': 'sad',
            'intensity': 0.8,
            'seq': 499,
          });
          await _pumpMicrotasks(tester);
          expect(renderState.cue?.tag, 'joy');

          // Motion cue updates channel to StageCueChannel.motion.
          server.emitEvent('emotion.tag', <String, dynamic>{
            'actor_id': 'character-default',
            'kind': 'motion',
            'tag': 'wave_hand',
            'intensity': 1.0,
            'seq': 501,
          });
          await _pumpMicrotasks(tester);
          expect(renderState.cue?.tag, 'wave_hand');
          expect(renderState.cueChannel, StageCueChannel.motion);

          // 4. Navigate Settings -> Search 'Display Models' -> DisplayModelsScreen
          // (calls display-model.list) -> ModelCustomizerScreen.
          await tester.tap(find.text('Settings'));
          await _pumpMicrotasks(tester, steps: 8);

          final searchField = find.byKey(const Key('settings-search-field'));
          await tester.tap(searchField);
          await _pumpMicrotasks(tester);
          await tester.enterText(searchField, 'Display Models');
          await _pumpMicrotasks(tester);
          await _tapVisible(
            tester,
            find.byKey(
              const ValueKey<String>(
                'settings-search-result-mdl-display-models',
              ),
            ),
          );
          await _pumpMicrotasks(tester, steps: 8);

          expect(find.byType(DisplayModelsScreen), findsOneWidget);
          expect(
            server.recordedCalls.any((c) => c.action == 'display-model.list'),
            isTrue,
          );
          expect(find.text('Default VRM'), findsOneWidget);

          // Open ModelCustomizerScreen for 'vrm-default'.
          await _tapVisible(
            tester,
            find.byKey(const ValueKey<String>('display-model-customize-vrm-default')),
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.byType(ModelCustomizerScreen), findsOneWidget);

          // 4a. Rename 'happy' expression capability and persist to stage-model.
          await _tapVisible(
            tester,
            find.byKey(
              const ValueKey<String>('cap-rename-expressionCapabilities-happy'),
            ),
          );
          await tester.enterText(
            find.byKey(const Key('cap-edit-field')),
            'Radiant Joy',
          );
          await _tapVisible(tester, find.byKey(const Key('cap-edit-commit')));
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.text('Radiant Joy'), findsOneWidget);

          // 4b. Switch to Outfits tab and add a wardrobe outfit slot.
          await _tapVisible(tester, find.text('Outfits (0)'));
          await _pumpMicrotasks(tester);
          await _enterVisibleText(
            tester,
            find.byKey(const Key('outfit-name-field')),
            'Starlight Cloak',
          );
          await _enterVisibleText(
            tester,
            find.byKey(const Key('outfit-tag-field')),
            'cloak',
          );
          await _enterVisibleText(
            tester,
            find.byKey(const Key('outfit-meshes-field')),
            'Body_Cloak, Hood_Mesh',
          );
          await _tapVisible(tester, find.byKey(const Key('outfit-add-button')));
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.text('Starlight Cloak'), findsOneWidget);

          // 4c. Switch to VFX & Auras tab and bind a new keyword to 'fire'.
          await _tapVisible(tester, find.text('VFX & Auras (4)'));
          await _pumpMicrotasks(tester);
          await _enterVisibleText(
            tester,
            find.byKey(const ValueKey<String>('vfx-input-fire')),
            'supernova',
          );
          await _tapVisible(
            tester,
            find.byKey(const ValueKey<String>('vfx-add-fire')),
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(
            find.byKey(const ValueKey<String>('vfx-chip-fire-supernova')),
            findsOneWidget,
          );

          // Verify all ModelCustomizerScreen edits persisted in MockDaemonServer.
          final updatedStageModel = await tester.runAsync(
            () => client.settingsGet('stage-model'),
          );
          final catalog = updatedStageModel!['catalog'] as List<dynamic>;
          final vrmRow = catalog.cast<Map<String, dynamic>>().firstWhere(
            (row) => row['id'] == 'vrm-default',
          );
          final exprs =
              (vrmRow['expressionCapabilities'] as List<dynamic>)
                  .cast<Map<String, dynamic>>();
          expect(
            exprs.firstWhere((e) => e['rawKey'] == 'happy')['label'],
            'Radiant Joy',
          );
          final outfits =
              (vrmRow['outfits'] as List<dynamic>).cast<Map<String, dynamic>>();
          expect(outfits, hasLength(1));
          expect(outfits.single['name'], 'Starlight Cloak');
          expect(outfits.single['meshes'], <String>['Body_Cloak', 'Hood_Mesh']);
          final vfx = vrmRow['vfxMappings'] as Map<String, dynamic>;
          expect(vfx['fire'] as List<dynamic>, contains('supernova'));

          expect(tester.takeException(), isNull);

          await _unmountCleanly(tester);
        },
      );
    },
  );
}
