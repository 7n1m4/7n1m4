// SPDX-License-Identifier: MIT

/// Opens an external URL. Injectable so widget tests can assert the exact
/// URLs handed to the launcher without opening a browser; production callers
/// wire this to `url_launcher`'s `launchUrl` in external-application mode.
typedef LaunchUrl = Future<bool> Function(Uri url);
