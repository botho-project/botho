Pod::Spec.new do |s|
  s.name = 'ExpoBothoWallet'
  s.version = '0.6.0'
  s.summary = 'Botho wallet bridge for iOS'
  s.author = 'Botho contributors'
  s.license = 'Apache-2.0'
  s.homepage = 'https://github.com/botho-project/botho'
  s.source = { :git => 'https://github.com/botho-project/botho.git' }
  s.platform = :ios, '16.4'
  s.swift_version = '5.9'
  s.static_framework = true
  s.dependency 'ExpoModulesCore'
  s.source_files = 'BothoWalletModule.swift', 'Generated/*.swift'
  s.vendored_frameworks = 'BothoMobile.xcframework'
  s.frameworks = 'Security', 'SystemConfiguration'
  s.libraries = 'c++'
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES' }
end
