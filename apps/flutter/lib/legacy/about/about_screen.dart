// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../connection/connection_settings.dart';
import '../../theme/app_theme.dart';
import '../../ui/launch_url.dart';
import 'third_party_notices.dart';

/// Static about page. No telemetry, no update checks (window chrome does not
/// move into the daemon per design-flutter-godot-pivot.md §4.1).
class AboutScreen extends StatelessWidget {
  const AboutScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return ListView(
      padding: const EdgeInsets.all(16),
      children: const <Widget>[
        Card(
          color: AppTheme.surface,
          child: Padding(
            padding: EdgeInsets.all(16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text('Anima', style: TextStyle(fontSize: 24, fontWeight: FontWeight.bold)),
                SizedBox(height: 8),
                Text('Full stage UI driven by anima-daemon.'),
                SizedBox(height: 12),
                Text(
                  'The Rust daemon owns all core state. Flutter is the sole '
                  'renderer: it renders models natively on desktop and mobile '
                  'and talks to the daemon over the gateway.',
                ),
              ],
            ),
          ),
        ),
        ListTile(
          title: Text('Gateway protocol'),
          subtitle: Text(
            'airi-channel/1 · JSON text frames · WS /ws '
            ':${ConnectionSettings.defaultPort}',
          ),
        ),
        ListTile(
          title: Text('Design reference'),
          subtitle: Text('docs/design-flutter-godot-pivot.md'),
        ),
        ListTile(
          title: Text('License'),
          subtitle: Text('$projectLicenseSummary · Anima source code'),
        ),
        AboutBuildInfoCard(),
        AboutLinksSection(),
        _NoticesTile(),
      ],
    );
  }
}

/// Official links to this repository and its documentation.
const List<({String label, String url, IconData icon})> aboutLinks =
    <({String label, String url, IconData icon})>[
  (
    label: 'Documentation',
    url: 'https://github.com/7n1m4/7n1m4/tree/main/docs',
    icon: Icons.description_outlined,
  ),
  (
    label: 'GitHub',
    url: 'https://github.com/7n1m4/7n1m4',
    icon: Icons.code,
  ),
];

/// Reads a build stamp by its `--dart-define` name.
typedef BuildDefineLookup = String Function(String name);

/// Displays this Flutter build's stamps without querying the repository or network.
class AboutBuildInfoCard extends StatelessWidget {
  const AboutBuildInfoCard({super.key, this.lookup});

  /// Overrides the compiled stamps in widget tests.
  @visibleForTesting
  final BuildDefineLookup? lookup;

  String _stamp(String key, String compiled, [String fallback = 'unspecified']) {
    final String value = (lookup?.call(key) ?? compiled).trim();
    return value.isEmpty ? fallback : value;
  }

  @override
  Widget build(BuildContext context) {
    final version = _stamp('VERSION', const String.fromEnvironment('VERSION'));
    final branch = _stamp('BRANCH', const String.fromEnvironment('BRANCH'));
    final commit = _stamp('COMMIT', const String.fromEnvironment('COMMIT'));
    final builtOn = _stamp(
      'BUILT_ON',
      const String.fromEnvironment('BUILT_ON'),
      'bundled build (no --dart-define values)',
    );
    return Card(
      color: AppTheme.surface,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            const Text(
              'Build info',
              style: TextStyle(fontSize: 18, fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 8),
            Text('Version: $version'),
            Text('Branch: $branch'),
            Text('Commit: $commit'),
            Text('Built on: $builtOn'),
          ],
        ),
      ),
    );
  }
}

/// [launch] is injectable so the exact URLs can be asserted without opening a
/// browser; production uses [_launchExternal].
class AboutLinksSection extends StatelessWidget {
  const AboutLinksSection({super.key, this.launch = _launchExternal});

  final LaunchUrl launch;

  static Future<bool> _launchExternal(Uri url) =>
      launchUrl(url, mode: LaunchMode.externalApplication);

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        const Padding(
          padding: EdgeInsets.fromLTRB(16, 12, 16, 4),
          child: Text(
            'Links',
            style: TextStyle(fontSize: 18, fontWeight: FontWeight.w600),
          ),
        ),
        for (final ({String label, String url, IconData icon}) link in aboutLinks)
          ListTile(
            leading: Icon(link.icon),
            title: Text(link.label),
            subtitle: Text(link.url),
            onTap: () => launch(Uri.parse(link.url)),
          ),
      ],
    );
  }
}

/// Opens the bundled notice set. The assets are declared in
/// `apps/flutter/pubspec.yaml`, so this resolves inside an AAB/IPA with no
/// network and no repository checkout.
class _NoticesTile extends StatelessWidget {
  const _NoticesTile();

  @override
  Widget build(BuildContext context) {
    return ListTile(
      leading: const Icon(Icons.description_outlined),
      title: const Text('Third-party notices'),
      subtitle: const Text('Bundled license texts and distribution notices'),
      trailing: const Icon(Icons.chevron_right),
      onTap: () => Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (BuildContext context) => const ThirdPartyNoticesScreen(),
        ),
      ),
    );
  }
}

/// In-app access path for the bundled notice set and license texts.
class ThirdPartyNoticesScreen extends StatelessWidget {
  const ThirdPartyNoticesScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Third-party notices')),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: <Widget>[
          const Text(
            'The distribution notice set ships inside this build as '
            '$thirdPartyNoticesAssetPath. Verbatim license texts ship beside it '
            'under $licenseTextsAssetDirectory.',
          ),
          const SizedBox(height: 12),
          for (final String fact in distributionNoticeFacts)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: Text(fact),
            ),
          const Divider(),
          for (final BundledLicenseNotice notice in bundledLicenseNotices)
            ListTile(
              leading: const Icon(Icons.article_outlined),
              title: Text(notice.fileName),
              subtitle: Text(notice.covers),
              trailing: const Icon(Icons.chevron_right),
              onTap: () => _openText(context, notice),
            ),
        ],
      ),
    );
  }
}

Future<void> _openText(
  BuildContext context,
  BundledLicenseNotice notice,
) async {
  final String text = await rootBundle.loadString(notice.assetPath);
  if (!context.mounted) return;
  await Navigator.of(context).push(
    MaterialPageRoute<void>(
      builder: (BuildContext context) => Scaffold(
        appBar: AppBar(title: Text(notice.fileName)),
        body: SingleChildScrollView(
          padding: const EdgeInsets.all(16),
          child: SelectableText(text),
        ),
      ),
    ),
  );
}
