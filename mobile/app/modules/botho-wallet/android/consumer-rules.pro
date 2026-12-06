# JNA resolves structure fields, callback methods and native symbols by name.
-keep class com.sun.jna.** { *; }
-keep class uniffi.botho_mobile.** { *; }

# JNA also ships desktop window-handle helpers. Android supplies no AWT, and
# the wallet uses JNA only to load the Rust library and marshal its FFI types.
-dontwarn java.awt.Component
-dontwarn java.awt.GraphicsEnvironment
-dontwarn java.awt.HeadlessException
-dontwarn java.awt.Window
