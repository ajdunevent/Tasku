blueprints = custom_target(
  'blueprints',
  input: files(
    'ui/preferences-dialog.blp',
    'ui/task-page.blp',
    'ui/window.blp',
  ),
  output: [
    'preferences-dialog.ui',
    'task-page.ui',
    'window.ui',
  ],
  command: [
    find_program('blueprint-compiler'),
    'batch-compile',
    '@OUTDIR@',
    '@CURRENT_SOURCE_DIR@' / 'ui',
    '@INPUT@',
  ],
)

resources = gnome.compile_resources(
  'resources',
  'resources.gresource.xml',
  gresource_bundle: true,
  source_dir: [meson.current_build_dir(), meson.current_source_dir()],
  install: true,
  install_dir: pkgdatadir,
  dependencies: blueprints,
)
