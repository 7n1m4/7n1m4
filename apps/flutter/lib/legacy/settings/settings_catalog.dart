// SPDX-License-Identifier: MIT

import 'package:flutter/foundation.dart';

enum CatalogNodeKind { root, area, category, page, tool }

@immutable
class SettingsTopologyNode {
  SettingsTopologyNode({
    required this.id,
    required this.label,
    required this.shortLabel,
    required this.order,
    required this.parentId,
    List<String>? children,
    this.titleKey,
    this.description,
    this.descriptionKey,
    this.glyph,
    this.route,
    this.kind,
    this.desktopOnly,
    this.hidden,
    this.deprecated,
    this.clusterGroup,
    this.keywords = const <String>[],
  }) : children = children ?? <String>[];

  final String id;
  final String label;
  final String shortLabel;
  final String? titleKey;
  final String? description;
  final String? descriptionKey;
  final String? glyph;
  final String? route;
  final String? parentId;
  final List<String> children;
  final num order;
  final CatalogNodeKind? kind;
  final bool? desktopOnly;
  final bool? hidden;
  final bool? deprecated;
  final String? clusterGroup;
  final List<String> keywords;

  bool get visible => hidden != true && deprecated != true;
}

@immutable
class SettingsTopology {
  const SettingsTopology({
    required this.rootId,
    required this.nodesById,
  });

  final String rootId;
  final Map<String, SettingsTopologyNode> nodesById;

  Iterable<SettingsTopologyNode> orderedChildren(String parentId) {
    final children = nodesById[parentId]?.children;
    if (children == null) return const <SettingsTopologyNode>[];
    final nodes = <SettingsTopologyNode>[
      for (final id in children)
        if (nodesById[id] case final node?) node,
    ]..sort((a, b) => a.order.compareTo(b.order));
    return nodes;
  }
}

final SettingsTopology settingsCatalogTopology = _catalog(<SettingsTopologyNode>[
  SettingsTopologyNode(
    id: 'hub',
    label: 'Settings Hub',
    shortLabel: 'Hub',
    titleKey: 'settings.title',
    glyph: '設定',
    route: '/settings',
    order: 0,
    parentId: null,
    kind: CatalogNodeKind.root,
  ),
  SettingsTopologyNode(
    id: 'area-card',
    label: 'AIRI Card Editor',
    shortLabel: 'Cards',
    titleKey: 'settings.pages.card.title',
    descriptionKey: 'settings.pages.card.description',
    description: 'Create, edit, and manage character cards, import custom presets, or discover new ones online.',
    glyph: '姿',
    clusterGroup: 'CHARACTER & SCENE 姿',
    route: '/settings/airi-card',
    keywords: const <String>['persona', 'oc', 'character sheet'],
    order: 1,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-models',
    label: 'Companion Avatars',
    shortLabel: 'Avatars',
    titleKey: 'settings.pages.models.title',
    descriptionKey: 'settings.pages.models.description',
    description: 'Manage physical assets, animations, motion mappings, and stage placement for Live2D, VRM, Spine, and MMD.',
    glyph: '体',
    clusterGroup: 'CHARACTER & SCENE 姿',
    route: '/settings/models',
    order: 2,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-scene',
    label: 'Stage Backgrounds',
    shortLabel: 'Backgrounds',
    titleKey: 'settings.pages.scene.title',
    descriptionKey: 'settings.pages.scene.description',
    description: 'Customize virtual backdrops and stage wallpaper images for your characters. Hidden because backgrounds are client-local state with no settings screen.',
    glyph: '景',
    clusterGroup: 'CHARACTER & SCENE 姿',
    route: '/settings/scene',
    order: 3,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
    hidden: true,
  ),
  SettingsTopologyNode(
    id: 'area-memory',
    label: 'Memory Systems',
    shortLabel: 'Memory',
    titleKey: 'settings.pages.memory.title',
    descriptionKey: 'settings.pages.memory.description',
    description: 'Review daemon-backed short-term summaries and text journals.',
    glyph: '憶',
    clusterGroup: 'INTELLIGENCE 知',
    route: '/settings/memory',
    keywords: const <String>['stmm', 'ltmm', 'echo chips'],
    order: 4,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-modules',
    label: 'Companion Connectors',
    shortLabel: 'Connectors',
    titleKey: 'settings.pages.modules.title',
    descriptionKey: 'settings.pages.modules.description',
    description: 'Configure perception sensors, speech, hearing, consciousness, and integrations.',
    glyph: '部',
    clusterGroup: 'INTELLIGENCE 知',
    route: '/settings/modules',
    keywords: const <String>['tts', 'stt', 'vlm'],
    order: 5,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-providers',
    label: 'Inference Providers',
    shortLabel: 'Providers',
    titleKey: 'settings.pages.providers.title',
    descriptionKey: 'settings.pages.providers.description',
    description: 'Set up LLM brains, speech synthesis engines, and transcription providers.',
    glyph: '供',
    clusterGroup: 'INTELLIGENCE 知',
    route: '/settings/providers',
    keywords: const <String>['api key', 'model setup'],
    order: 6,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-sessions',
    label: 'Sessions',
    shortLabel: 'Sessions',
    titleKey: 'settings.pages.sessions.title',
    descriptionKey: 'settings.pages.sessions.description',
    description: 'Browse, import, and export chats.',
    glyph: '談',
    clusterGroup: 'INTELLIGENCE 知',
    route: '/settings/sessions',
    keywords: const <String>['conversation', 'transcript'],
    order: 6,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-data',
    label: 'Data Management',
    shortLabel: 'Data',
    titleKey: 'settings.pages.data.title',
    descriptionKey: 'settings.pages.data.description',
    description: 'Backup, restore, and manage cached assets or IndexedDB persistence stores through the externally supplied data screen.',
    glyph: '庫',
    clusterGroup: 'INTELLIGENCE 知',
    route: '/settings/data',
    keywords: const <String>['storage', 'export data'],
    order: 7,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-system',
    label: 'System Preferences',
    shortLabel: 'System',
    titleKey: 'settings.pages.system.title',
    descriptionKey: 'settings.pages.system.description',
    description: 'Customize app language, 24-color theme palette, vibrancy, and user identity.',
    glyph: '系',
    clusterGroup: 'SYSTEM 系',
    route: '/settings/system',
    keywords: const <String>['locale', 'appearance'],
    order: 8,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-stage',
    label: 'Floating Controls',
    shortLabel: 'Controls',
    titleKey: 'settings.pages.stage.title',
    descriptionKey: 'settings.pages.stage.description',
    description: 'Customize floating action strip slots, docking edge, and quick triggers.',
    glyph: '盤',
    clusterGroup: 'SYSTEM 系',
    route: '/settings/stage',
    keywords: const <String>['control strip', 'shortcut bar'],
    order: 9,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
  ),
  SettingsTopologyNode(
    id: 'area-docs',
    label: 'Documentation',
    shortLabel: 'Docs',
    titleKey: 'settings.pages.docs.title',
    descriptionKey: 'settings.pages.docs.description',
    description: 'Access tutorials, architectural overviews, API guides, and manual reference. Hidden because no bundled docs screen is available.',
    glyph: '書',
    clusterGroup: 'SYSTEM 系',
    route: '/settings/docs',
    order: 10,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
    hidden: true,
  ),
  SettingsTopologyNode(
    id: 'area-about',
    label: 'About AIRI',
    shortLabel: 'About',
    route: '/settings/about',
    order: 11,
    parentId: 'hub',
    kind: CatalogNodeKind.area,
    hidden: true,
  ),
  SettingsTopologyNode(
    id: 'mem-dream-signals',
    label: 'The Dream State',
    shortLabel: 'Dreams',
    titleKey: 'settings.pages.memory.dream.title',
    description: 'Configure idle-time consolidation, journaling density, and dream triggers for the active character.',
    glyph: '夢',
    clusterGroup: 'INTELLIGENCE 知',
    route: '/settings/memory/dream',
    keywords: const <String>['dream', 'dream state', 'consolidation', 'journaling', 'afk'],
    order: 1,
    parentId: 'area-memory',
    kind: CatalogNodeKind.page,
  ),
  SettingsTopologyNode(
    id: 'card-stickers',
    label: 'Stickers',
    shortLabel: 'Stickers',
    titleKey: 'settings.pages.card.stickers.title',
    description: 'Manage the daemon-backed reaction sticker library.',
    glyph: '貼',
    clusterGroup: 'CHARACTER & SCENE 姿',
    route: '/settings/airi-card/stickers',
    keywords: const <String>['sticker', 'stickers', 'reaction'],
    order: 2,
    parentId: 'area-card',
    kind: CatalogNodeKind.page,
  ),
  SettingsTopologyNode(
    id: 'mdl-display-models',
    label: 'Display Models',
    shortLabel: 'Models',
    titleKey: 'settings.pages.models.display_models.title',
    description: 'Pick the companion avatar shown on stage from the daemon catalog and bundled presets.',
    glyph: '像',
    clusterGroup: 'CHARACTER & SCENE 姿',
    route: '/settings/models/display-models',
    keywords: const <String>['display model', 'avatar', 'vrm', 'live2d', 'catalog'],
    order: 1,
    parentId: 'area-models',
    kind: CatalogNodeKind.page,
  ),
  SettingsTopologyNode(
    id: 'mdl-explore',
    label: 'Discover Avatars',
    shortLabel: 'Explore',
    titleKey: 'settings.pages.models.explore.title',
    descriptionKey: 'settings.pages.models.explore.description',
    description: 'Explore community archives, external repositories, and free model libraries for VRM, Live2D, Spine, and MMD.',
    glyph: '探',
    clusterGroup: 'CHARACTER & SCENE 姿',
    route: '/settings/models/explore',
    keywords: const <String>['explore', 'discover', 'download', 'marketplace'],
    order: 2,
    parentId: 'area-models',
    kind: CatalogNodeKind.page,
  ),
  SettingsTopologyNode(
    id: 'mdl-emotions',
    label: 'Emotion Calibration',
    shortLabel: 'Emotions',
    titleKey: 'settings.pages.models.emotions.title',
    descriptionKey: 'settings.pages.models.emotions.description',
    description: 'Connect emotional cues from dialogue to avatar facial morphs and body motions.',
    glyph: '情',
    clusterGroup: 'CHARACTER & SCENE 姿',
    route: '/settings/models/emotions',
    keywords: const <String>['emotion', 'expression', 'calibration', 'act', 'morph'],
    order: 3,
    parentId: 'area-models',
    kind: CatalogNodeKind.page,
  ),
  SettingsTopologyNode(
    id: 'mod-artistry',
    label: 'Artistry (Deprecated)',
    shortLabel: 'Art',
    titleKey: 'settings.pages.modules.artistry.title',
    descriptionKey: 'settings.pages.modules.artistry.description',
    description: 'Image generation is deprecated.',
    glyph: '画',
    clusterGroup: 'PERCEPTION & FACULTIES 感',
    route: '/settings/modules/artistry',
    order: 5,
    parentId: 'area-modules',
    kind: CatalogNodeKind.page,
    hidden: true,
    deprecated: true,
  ),
  SettingsTopologyNode(
    id: 'mod-audio-llm',
    label: 'Audio & LLM',
    shortLabel: 'AudioLLM',
    titleKey: 'settings.pages.modules.audio_llm.title',
    description: 'Daemon-owned audio device, local LLM, and consciousness (LLM provider) selection.',
    glyph: '音',
    clusterGroup: 'PERCEPTION & FACULTIES 感',
    route: '/settings/modules/audio-llm',
    keywords: const <String>['audio', 'llm', 'consciousness', 'microphone'],
    order: 6,
    parentId: 'area-modules',
    kind: CatalogNodeKind.page,
  ),

  SettingsTopologyNode(
    id: 'mod-dating-sim',
    label: 'Dating Sim',
    shortLabel: 'Dating',
    titleKey: 'settings.pages.modules.dating_sim.title',
    description: 'Configure dating-sim gameplay settings.',
    glyph: '恋',
    clusterGroup: 'PERCEPTION & FACULTIES 感',
    route: '/settings/modules/dating-sim',
    keywords: const <String>['dating', 'sim', 'romance', 'scenery'],
    order: 7,
    parentId: 'area-modules',
    kind: CatalogNodeKind.page,
  ),

  SettingsTopologyNode(
    id: 'sys-connection',
    label: 'Connection & Downloads',
    shortLabel: 'Network',
    titleKey: 'settings.pages.connection.title',
    descriptionKey: 'settings.pages.connection.description',
    description: 'Configure server endpoints, local channel gateway, and model download credentials.',
    glyph: '網',
    clusterGroup: 'NETWORK 網',
    route: '/settings/system/connection',
    keywords: const <String>['websocket', 'wss', 'hugging face'],
    order: 1,
    parentId: 'area-system',
    kind: CatalogNodeKind.page,
  ),
  SettingsTopologyNode(
    id: 'sys-general',
    label: 'General Preferences',
    shortLabel: 'General',
    titleKey: 'settings.pages.system.general.title',
    descriptionKey: 'settings.pages.system.general.description',
    description: 'Interface language, date formats, fallback localization, and application startup defaults.',
    glyph: '通',
    clusterGroup: 'PREFERENCES 設',
    route: '/settings/system/general',
    keywords: const <String>['locale', 'i18n'],
    order: 3,
    parentId: 'area-system',
    kind: CatalogNodeKind.page,
  ),
]);

SettingsTopology _catalog(List<SettingsTopologyNode> nodes) {
  final byId = Map<String, SettingsTopologyNode>.unmodifiable({
    for (final node in nodes) node.id: node,
  });
  // Link only visible pairs, retaining hidden nodes for direct lookup.
  for (final node in byId.values) {
    final parent = byId[node.parentId];
    if (parent != null && parent.visible && node.visible) {
      parent.children.add(node.id);
    }
  }
  return SettingsTopology(rootId: 'hub', nodesById: byId);
}

List<String> resolveSettingsPath(SettingsTopology topology, String activeId) {
  if (!topology.nodesById.containsKey(activeId)) {
    return topology.rootId.isEmpty ? const <String>[] : <String>[topology.rootId];
  }

  final path = <String>[];
  final visited = <String>{};
  String? currentId = activeId;
  while (currentId != null) {
    if (!visited.add(currentId)) break;
    path.insert(0, currentId);
    currentId = topology.nodesById[currentId]?.parentId;
  }

  if (path.isNotEmpty && path.first != topology.rootId && topology.nodesById.containsKey(topology.rootId)) {
    path.insert(0, topology.rootId);
  }
  return path;
}