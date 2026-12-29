use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use dbx_plugin_sdk::{PluginEmitter, PluginError, PluginHandler, RequestContext};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::client::{
    ConfigFilter, CreateConfigRequest, CreateServiceRequest, InstanceFilter, LocalCSEClient,
    ServiceFilter, UpdateConfigRequest,
};
use crate::config::{deserialize_null_default, parse_lifecycle};

pub const PLUGIN_ID: &str = "io.github.forthedreamhy.localcse";
pub const PLUGIN_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub struct LocalCSEPlugin {
    pub(crate) clients: RwLock<HashMap<String, Arc<LocalCSEClient>>>,
}

impl LocalCSEPlugin {
    pub fn new() -> Self {
        Self::default()
    }

    fn get_client(&self, connection_id: &str) -> Result<Arc<LocalCSEClient>, PluginError> {
        let id = connection_id.trim();
        if id.is_empty() {
            return Err(PluginError::new(-32602, "Missing connectionId"));
        }
        let guard = self
            .clients
            .read()
            .map_err(|_| PluginError::new(-32000, "Connection registry is poisoned"))?;
        guard
            .get(id)
            .cloned()
            .ok_or_else(|| PluginError::new(-32002, "Connection is not active"))
    }

    pub(crate) fn find_client(&self, connection_id: &str) -> Option<Arc<LocalCSEClient>> {
        let id = connection_id.trim();
        if id.is_empty() {
            return None;
        }
        self.clients
            .read()
            .ok()
            .and_then(|guard| guard.get(id).cloned())
    }

    fn handle_connection_test(&self, params: Value) -> Result<Value, PluginError> {
        let settings = parse_lifecycle(&params).map_err(|e| PluginError::new(-32602, e))?;
        let client = LocalCSEClient::new(settings.clone());
        let overview = match client.get_overview() {
            Ok(o) => o,
            Err(err) => {
                return Ok(json!({
                    "success": false,
                    "message": err,
                }));
            }
        };
        let mut msg = format!(
            "Connected to LocalCSE ({}): {} apps, {} services ({} online), {} instances",
            settings.display_endpoint(),
            overview.statistics.apps.count,
            overview.statistics.services.count,
            overview.statistics.services.online_count,
            overview.statistics.instances.count,
        );
        if overview.kie_available {
            msg.push_str(&format!(", {} configs", overview.config_total));
        } else if !overview.kie_error.is_empty() {
            msg.push_str(&format!(" (Kie warning: {})", overview.kie_error));
        }
        Ok(json!({
            "success": true,
            "message": msg,
            "overview": overview,
        }))
    }

    fn handle_connection_connect(&self, params: Value) -> Result<Value, PluginError> {
        let settings = parse_lifecycle(&params).map_err(|e| PluginError::new(-32602, e))?;
        if settings.id.is_empty() {
            return Err(PluginError::new(-32602, "Missing connection id"));
        }
        let client = Arc::new(LocalCSEClient::new(settings.clone()));
        if let Err(err) = client.get_statistics() {
            return Err(PluginError::new(
                -32000,
                format!(
                    "Failed to connect to LocalCSE ({}): {err}",
                    settings.display_endpoint()
                ),
            ));
        }
        let mut guard = self
            .clients
            .write()
            .map_err(|_| PluginError::new(-32000, "Connection registry is poisoned"))?;
        guard.insert(settings.id.clone(), client);
        Ok(json!({
            "success": true,
            "summary": settings.summary(),
        }))
    }

    fn handle_connection_disconnect(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Default, Deserialize)]
        struct ConnRef {
            #[serde(default, deserialize_with = "deserialize_null_default")]
            id: String,
        }
        #[derive(Default, Deserialize)]
        struct DisconnectParams {
            #[serde(default, deserialize_with = "deserialize_null_default")]
            connection: ConnRef,
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
        }

        let payload: DisconnectParams = serde_json::from_value(params)
            .map_err(|_| PluginError::new(-32602, "Invalid disconnect parameters"))?;
        let id = if !payload.connection.id.trim().is_empty() {
            payload.connection.id.trim().to_string()
        } else {
            payload.connection_id.trim().to_string()
        };
        if !id.is_empty() {
            if let Ok(mut guard) = self.clients.write() {
                guard.remove(&id);
            }
        }
        Ok(json!({ "success": true }))
    }

    // --- Workbench RPC handlers ---

    fn handle_get_overview(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let overview = client
            .get_overview()
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(overview)
    }

    fn handle_list_services(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "appId",
                deserialize_with = "deserialize_null_default"
            )]
            app_id: String,
            #[serde(
                default,
                rename = "serviceName",
                deserialize_with = "deserialize_null_default"
            )]
            service_name: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            environment: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            version: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            search: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let services = client
            .list_services(
                &ServiceFilter {
                    app_id: req.app_id,
                    service_name: req.service_name,
                    environment: req.environment,
                    version: req.version,
                    search: req.search,
                },
                "all",
            )
            .map_err(|e| PluginError::new(-32000, e))?;
        Ok(json!({
            "total": services.len(),
            "services": services,
        }))
    }

    fn handle_get_service(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "serviceId",
                deserialize_with = "deserialize_null_default"
            )]
            service_id: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let detail = client
            .get_service_detail(&req.service_id)
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(detail)
    }

    fn handle_get_schema(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "serviceId",
                deserialize_with = "deserialize_null_default"
            )]
            service_id: String,
            #[serde(
                default,
                rename = "schemaId",
                deserialize_with = "deserialize_null_default"
            )]
            schema_id: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let info = client
            .get_service_schema(&req.service_id, &req.schema_id)
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(info)
    }

    fn handle_create_service(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(flatten)]
            service: CreateServiceRequest,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        let service_id = client
            .create_service(&req.service)
            .map_err(|e| PluginError::new(-32000, e))?;
        Ok(json!({
            "success": true,
            "serviceId": service_id,
        }))
    }

    fn handle_delete_service(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "serviceId",
                deserialize_with = "deserialize_null_default"
            )]
            service_id: String,
            #[serde(default)]
            force: Option<bool>,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        let force = req.force.unwrap_or(true);
        client
            .delete_service(&req.service_id, force)
            .map_err(|e| PluginError::new(-32000, e))?;
        Ok(json!({ "success": true }))
    }

    fn handle_list_instances(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "serviceId",
                deserialize_with = "deserialize_null_default"
            )]
            service_id: String,
            #[serde(
                default,
                rename = "appId",
                deserialize_with = "deserialize_null_default"
            )]
            app_id: String,
            #[serde(
                default,
                rename = "serviceName",
                deserialize_with = "deserialize_null_default"
            )]
            service_name: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            status: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            search: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let instances = client
            .list_instances(&InstanceFilter {
                service_id: req.service_id,
                app_id: req.app_id,
                service_name: req.service_name,
                status: req.status,
                search: req.search,
            })
            .map_err(|e| PluginError::new(-32000, e))?;
        Ok(json!({
            "total": instances.len(),
            "instances": instances,
        }))
    }

    fn handle_update_instance_status(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "serviceId",
                deserialize_with = "deserialize_null_default"
            )]
            service_id: String,
            #[serde(
                default,
                rename = "instanceId",
                deserialize_with = "deserialize_null_default"
            )]
            instance_id: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            status: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        client
            .update_instance_status(&req.service_id, &req.instance_id, &req.status)
            .map_err(|e| PluginError::new(-32000, e))?;
        Ok(json!({
            "success": true,
            "serviceId": req.service_id,
            "instanceId": req.instance_id,
            "status": req.status.trim().to_ascii_uppercase(),
        }))
    }

    fn handle_deregister_instance(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "serviceId",
                deserialize_with = "deserialize_null_default"
            )]
            service_id: String,
            #[serde(
                default,
                rename = "instanceId",
                deserialize_with = "deserialize_null_default"
            )]
            instance_id: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        client
            .deregister_instance(&req.service_id, &req.instance_id)
            .map_err(|e| PluginError::new(-32000, e))?;
        Ok(json!({ "success": true }))
    }

    fn handle_list_configs(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            key: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            status: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            app: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            service: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            environment: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            label: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            search: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let list = client
            .list_configs(&ConfigFilter {
                key: req.key,
                status: req.status,
                app: req.app,
                service: req.service,
                environment: req.environment,
                label: req.label,
                search: req.search,
            })
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(list)
    }

    fn handle_get_config(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "kvId",
                deserialize_with = "deserialize_null_default"
            )]
            kv_id: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let kv = client
            .get_config(&req.kv_id)
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(kv)
    }

    fn handle_create_config(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            key: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            value: String,
            #[serde(
                default,
                rename = "valueType",
                deserialize_with = "deserialize_null_default"
            )]
            value_type: String,
            #[serde(
                default,
                rename = "value_type",
                deserialize_with = "deserialize_null_default"
            )]
            value_type_raw: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            status: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            labels: std::collections::BTreeMap<String, String>,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        let vt = if !req.value_type.is_empty() {
            req.value_type
        } else {
            req.value_type_raw
        };
        let kv = client
            .create_config(CreateConfigRequest {
                key: req.key,
                value: req.value,
                value_type: vt,
                status: req.status,
                labels: req.labels,
            })
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(kv)
    }

    fn handle_update_config(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "kvId",
                deserialize_with = "deserialize_null_default"
            )]
            kv_id: String,
            #[serde(default)]
            value: Option<String>,
            #[serde(default)]
            status: Option<String>,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        let kv = client
            .update_config(
                &req.kv_id,
                UpdateConfigRequest {
                    value: req.value,
                    status: req.status,
                },
            )
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(kv)
    }

    fn handle_delete_config(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "kvId",
                deserialize_with = "deserialize_null_default"
            )]
            kv_id: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        client
            .delete_config(&req.kv_id)
            .map_err(|e| PluginError::new(-32000, e))?;
        Ok(json!({ "success": true }))
    }

    fn handle_get_config_history(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "kvId",
                deserialize_with = "deserialize_null_default"
            )]
            kv_id: String,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        let history = client
            .get_config_history(&req.kv_id)
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(history)
    }

    fn handle_rollback_config(&self, params: Value) -> Result<Value, PluginError> {
        #[derive(Deserialize)]
        struct Req {
            #[serde(
                default,
                rename = "connectionId",
                deserialize_with = "deserialize_null_default"
            )]
            connection_id: String,
            #[serde(
                default,
                rename = "kvId",
                deserialize_with = "deserialize_null_default"
            )]
            kv_id: String,
            #[serde(default, deserialize_with = "deserialize_null_default")]
            revision: i64,
        }
        let req: Req = parse_params(params)?;
        let client = self.get_client(&req.connection_id)?;
        ensure_writable(&client)?;
        let kv = client
            .rollback_config(&req.kv_id, req.revision)
            .map_err(|e| PluginError::new(-32000, e))?;
        to_json_value(kv)
    }
}

impl PluginHandler for LocalCSEPlugin {
    fn handle(
        &self,
        _context: RequestContext,
        method: &str,
        params: Value,
        _emitter: &PluginEmitter,
    ) -> Result<Value, PluginError> {
        match method {
            "connection/test" => self.handle_connection_test(params),
            "connection/connect" => self.handle_connection_connect(params),
            "connection/disconnect" => self.handle_connection_disconnect(params),
            "mcp/tools" => Ok(self.handle_mcp_tools()),
            "mcp/call" => self.handle_mcp_call(params),

            // Workbench RPC methods
            "localcse/getOverview" => self.handle_get_overview(params),
            "localcse/listServices" => self.handle_list_services(params),
            "localcse/getService" => self.handle_get_service(params),
            "localcse/getSchema" => self.handle_get_schema(params),
            "localcse/createService" => self.handle_create_service(params),
            "localcse/deleteService" => self.handle_delete_service(params),
            "localcse/listInstances" => self.handle_list_instances(params),
            "localcse/updateInstanceStatus" => self.handle_update_instance_status(params),
            "localcse/deregisterInstance" => self.handle_deregister_instance(params),
            "localcse/listConfigs" => self.handle_list_configs(params),
            "localcse/getConfig" => self.handle_get_config(params),
            "localcse/createConfig" => self.handle_create_config(params),
            "localcse/updateConfig" => self.handle_update_config(params),
            "localcse/deleteConfig" => self.handle_delete_config(params),
            "localcse/getConfigHistory" => self.handle_get_config_history(params),
            "localcse/rollbackConfig" => self.handle_rollback_config(params),
            _ => Err(PluginError::method_not_found(method)),
        }
    }
}

fn ensure_writable(client: &LocalCSEClient) -> Result<(), PluginError> {
    if client.settings().read_only {
        return Err(PluginError::new(
            -32003,
            "Connection is read-only; write operations are disabled",
        ));
    }
    Ok(())
}

fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, PluginError> {
    serde_json::from_value(params).map_err(|_| PluginError::new(-32602, "Invalid parameters"))
}

fn to_json_value<T: serde::Serialize>(value: T) -> Result<Value, PluginError> {
    serde_json::to_value(value).map_err(|e| PluginError::new(-32603, e.to_string()))
}
