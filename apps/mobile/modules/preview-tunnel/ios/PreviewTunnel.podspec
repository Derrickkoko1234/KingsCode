Pod::Spec.new do |s|
  s.name = 'PreviewTunnel'
  s.version = '1.0.0'
  s.summary = 'Loopback relay for KingsCode dev server previews'
  s.homepage = 'https://github.com/Derrickkoko1234/KingsCode'
  s.author = 'KingsCode'
  s.license = { :type => 'MIT' }
  s.source = { :git => "#{s.homepage}.git" }
  s.platform = :ios, '16.4'
  s.swift_version = '5.9'
  s.static_framework = true
  s.dependency 'ExpoModulesCore'
  s.source_files = '*.swift'
end
