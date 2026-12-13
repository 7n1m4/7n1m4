// SPDX-License-Identifier: GPL-3.0-or-later

import 'package:flutter/material.dart';
import 'package:url_launcher/url_launcher.dart';

/// Opens an external download page. Injectable so widget tests can assert
/// the exact URLs without opening a browser (same seam as the About links).
typedef ModelExploreLaunchUrl = Future<bool> Function(Uri url);

/// One community spotlight entry, mirrored from `SPOTLIGHT_MODELS` in
/// the deleted `packages/stage-ui/src/constants/marketplaces.ts`
/// (web-death C3, `f40c2d277`; the former Vue explore page).
/// Only the fields this screen renders are carried.
class _SpotlightEntry {
  const _SpotlightEntry({
    required this.id,
    required this.name,
    required this.format,
    required this.formatLabel,
    required this.downloadUrl,
    required this.sourceSiteName,
    required this.description,
  });

  final String id;
  final String name;
  final String format;
  final String formatLabel;
  final String downloadUrl;
  final String sourceSiteName;
  final String description;
}

const List<_SpotlightEntry> _spotlightModels = <_SpotlightEntry>[
  _SpotlightEntry(
    id: 'vroid-you-canaria',
    name: 'You Canaria',
    format: 'vrm',
    formatLabel: 'VRM (3D)',
    downloadUrl: 'https://hub.vroid.com/en/characters/8296139918079963140/models/768260972038234419',
    sourceSiteName: 'VRoid Hub',
    description: 'Canary themed anime 3D companion avatar in VRM format.',
  ),
  _SpotlightEntry(
    id: 'vroid-sunna',
    name: 'SUNNA (Tea Break)',
    format: 'vrm',
    formatLabel: 'VRM (3D)',
    downloadUrl: 'https://hub.vroid.com/en/characters/9068578537763345614/models/5954634722265640249',
    sourceSiteName: 'VRoid Hub',
    description: 'Anime girl 3D companion avatar, afternoon tea theme.',
  ),
  _SpotlightEntry(
    id: 'kofi-dg-sheli',
    name: 'Sheli (Snow Leopard)',
    format: 'live2d',
    formatLabel: 'Live2D (.model3.json)',
    downloadUrl: 'https://ko-fi.com/s/d38a69fa43',
    sourceSiteName: 'DG Studio (Ko-fi)',
    description: 'Snow leopard kemonomimi Live2D model (free to try).',
  ),
  _SpotlightEntry(
    id: 'itch-garnet',
    name: 'Garnet',
    format: 'live2d',
    formatLabel: 'Live2D (.model3.json)',
    downloadUrl: 'https://salmon-snake.itch.io/garnet-live2d-a-free-model',
    sourceSiteName: 'itch.io',
    description: 'Free animated anime girl Live2D companion model.',
  ),
  _SpotlightEntry(
    id: 'steam-nikke-c491',
    name: 'NIKKE Auto c491',
    format: 'spine',
    formatLabel: 'Spine (.lpk)',
    downloadUrl:
        'https://steamcommunity.com/sharedfiles/filedetails/?id=3259384997',
    sourceSiteName: 'Steam Workshop',
    description: 'Goddess of Victory: Nikke animated Spine character avatar.',
  ),
  _SpotlightEntry(
    id: 'steam-nikke-sora',
    name: '[NIKKE] Sora Spring Flight (Alt)',
    format: 'spine',
    formatLabel: 'Spine (.lpk)',
    downloadUrl:
        'https://steamcommunity.com/sharedfiles/filedetails/?id=3714446785',
    sourceSiteName: 'Steam Workshop',
    description:
        'Goddess of Victory: Nikke - Sora Spring Flight animated Spine avatar.',
  ),
  _SpotlightEntry(
    id: 'hololive-gura',
    name: 'Gawr Gura',
    format: 'mmd',
    formatLabel: 'MMD (.pmx)',
    downloadUrl: 'https://drive.google.com/file/d/19W5SARdBDbsqe3ViERk3SRhtIHHpmTBq/view?usp=drive_link',
    sourceSiteName: 'VChaVCha',
    description: 'Hololive English -Myth- 3D model.',
  ),
  _SpotlightEntry(
    id: 'hololive-baelz',
    name: 'Hakos Baelz',
    format: 'mmd',
    formatLabel: 'MMD (.pmx)',
    downloadUrl: 'https://3d.nicovideo.jp/works/td94990',
    sourceSiteName: 'NicoNico 3D / VChaVCha',
    description: 'Hololive English -Council- 3D model.',
  ),
];

const List<String> _filterFormats = <String>[
  'all',
  'vrm',
  'live2d',
  'spine',
  'mmd',
];

/// Discover community avatars, mirroring the Vue
/// `settings/models/explore.vue` page: a format filter over spotlight
/// entries, each opening its external download page. Nothing is downloaded
/// or written to daemon state from here.
class ModelExploreScreen extends StatefulWidget {
  const ModelExploreScreen({super.key, this.launch = _launchExternal});

  final ModelExploreLaunchUrl launch;

  static Future<bool> _launchExternal(Uri url) =>
      launchUrl(url, mode: LaunchMode.externalApplication);

  @override
  State<ModelExploreScreen> createState() => _ModelExploreScreenState();
}

class _ModelExploreScreenState extends State<ModelExploreScreen> {
  String _filter = 'all';
  String? _status;

  List<_SpotlightEntry> get _visible => _spotlightModels
      .where((entry) => _filter == 'all' || entry.format == _filter)
      .toList(growable: false);

  Future<void> _open(_SpotlightEntry entry) async {
    final url = Uri.tryParse(entry.downloadUrl);
    if (url == null) {
      setState(
        () => _status = 'No download page is available for ${entry.name}.',
      );
      return;
    }
    var opened = false;
    try {
      opened = await widget.launch(url);
    } on Object {
      opened = false;
    }
    if (!mounted) return;
    setState(
      () => _status = opened
          ? 'Opened the download page for ${entry.name}.'
          : 'Could not open the download page for ${entry.name}.',
    );
  }

  static String _filterLabel(String format) => switch (format) {
    'vrm' => 'VRM (3D)',
    'live2d' => 'Live2D (2D)',
    'spine' => 'Spine (2D)',
    'mmd' => 'MMD',
    _ => 'All Formats',
  };

  @override
  Widget build(BuildContext context) {
    final visible = _visible;
    return Scaffold(
      appBar: AppBar(title: const Text('Discover Avatars')),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: <Widget>[
          const Text(
            'Explore community archives, external repositories, and free '
            'model libraries for VRM, Live2D, Spine, and MMD. Entries open '
            'their source download page in your browser.',
          ),
          const SizedBox(height: 12),
          Wrap(
            spacing: 8,
            children: <Widget>[
              for (final format in _filterFormats)
                ChoiceChip(
                  key: ValueKey<String>('explore-filter-$format'),
                  label: Text(_filterLabel(format)),
                  selected: _filter == format,
                  onSelected: (_) => setState(() => _filter = format),
                ),
            ],
          ),
          if (_status != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_status!, key: const Key('explore-status')),
            ),
          const SizedBox(height: 8),
          if (visible.isEmpty)
            const ListTile(title: Text('No models in this format.'))
          else
            for (final entry in visible)
              ListTile(
                key: ValueKey<String>('explore-model-${entry.id}'),
                leading: const Icon(Icons.public_outlined),
                title: Text(entry.name),
                subtitle: Text(
                  '${entry.formatLabel} · ${entry.sourceSiteName}\n'
                  '${entry.description}',
                ),
                trailing: const Icon(Icons.open_in_new),
                onTap: () => _open(entry),
              ),
        ],
      ),
    );
  }
}
