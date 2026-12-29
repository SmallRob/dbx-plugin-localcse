use dbx_plugin_localcse::client::ensure_crypto_provider;
use dbx_plugin_localcse::handler::{LocalCSEPlugin, PLUGIN_ID, PLUGIN_VERSION};
use dbx_plugin_sdk::{PluginMetadata, PluginServer};

fn main() -> std::io::Result<()> {
    ensure_crypto_provider();
    let metadata = PluginMetadata::new(PLUGIN_ID, PLUGIN_VERSION).with_capability("connections");
    PluginServer::new(metadata, LocalCSEPlugin::new()).serve()
}
