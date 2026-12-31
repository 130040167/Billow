require 'json'
require 'yaml'
require 'open3'

# Reads project.yml for tool/ios/release-project.mjs, which holds the rules.
edition = ARGV.first
abort 'Expected a Mihomo or Rust edition' unless %w[mihomo rust].include?(edition)

platform = 'src-tauri/gen/apple'
kernel_version = if edition == 'rust'
  metadata, status = Open3.capture2('cargo', 'metadata', '--no-deps', '--format-version', '1',
                                    '--manifest-path', 'native-kernel/Cargo.toml')
  abort 'Could not read the Rust kernel version' unless status.success?
  JSON.parse(metadata).fetch('packages').find { |pkg| pkg.fetch('name') == 'billow-kernel' }.fetch('version')
else
  JSON.parse(File.read('tool/ios/mihomo-ios.json')).fetch('version')
end

project = YAML.safe_load(File.read("#{platform}/project.yml"))
output, status = Open3.capture2e('node', 'tool/ios/release-project.mjs', edition, kernel_version,
                                 "#{platform}/project.release.json", stdin_data: JSON.generate(project))
abort "Could not write the release project\n#{output}" unless status.success?
