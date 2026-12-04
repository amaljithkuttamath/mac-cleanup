use crate::{command, stale};
use macctl_core::{ActionSpec, ApiError, Result, decode, new_id, to_value};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Volume {
    pub device: String,
    pub uuid: String,
    pub container_uuid: String,
    pub roles: Vec<String>,
    pub filesystem: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub uuid: String,
    pub name: String,
    pub xid: u64,
    pub sealed: Option<bool>,
    pub purgeable: Option<bool>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    volume: String,
    uuid: String,
}
pub(crate) fn uuid(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    if bytes.len() != 36
        || !bytes.iter().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                *b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(ApiError::invalid(
            "Exact canonical snapshot/volume UUID required",
        ));
    }
    Ok(value.to_ascii_uppercase())
}
pub(crate) fn volume_argument(value: &str) -> Result<()> {
    if value.len() > 4096 || value.contains('\0') || value.is_empty() {
        return Err(ApiError::invalid("Invalid volume"));
    }
    if value.starts_with('/') {
        if std::path::Path::new(value)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(ApiError::invalid("Parent traversal in volume path"));
        }
        return Ok(());
    }
    let pieces: Vec<_> = value
        .strip_prefix("disk")
        .unwrap_or("")
        .split('s')
        .collect();
    if pieces.len() < 2
        || pieces.len() > 3
        || pieces
            .iter()
            .any(|v| v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(ApiError::invalid(
            "volume must be an absolute mount path or diskXsY identifier",
        ));
    }
    Ok(())
}
fn invalid_native(message: &str) -> ApiError {
    ApiError::new("UNSUPPORTED_NATIVE_RESPONSE", message, 7)
}
pub(crate) fn parse_volume(info: &Value, containers: &Value) -> Result<Volume> {
    let device = info["DeviceIdentifier"]
        .as_str()
        .ok_or_else(|| invalid_native("diskutil info omitted DeviceIdentifier"))?;
    volume_argument(device)?;
    let filesystem = info["FilesystemType"].as_str().unwrap_or("");
    if !filesystem.eq_ignore_ascii_case("apfs") {
        return Err(ApiError::unsupported(
            "Snapshot mutation requires an APFS volume",
        ));
    }
    let info_uuid = uuid(
        info["VolumeUUID"]
            .as_str()
            .ok_or_else(|| invalid_native("diskutil info omitted VolumeUUID"))?,
    )?;
    let containers = containers["Containers"]
        .as_array()
        .ok_or_else(|| invalid_native("APFS container inventory missing"))?;
    for container in containers {
        if let Some(volumes) = container["Volumes"].as_array() {
            for volume in volumes {
                let volume_uuid = volume["APFSVolumeUUID"].as_str().and_then(|v| uuid(v).ok());
                if volume["DeviceIdentifier"] == device
                    && volume_uuid.as_deref() == Some(&info_uuid)
                {
                    let roles = volume["Roles"]
                        .as_array()
                        .ok_or_else(|| invalid_native("APFS volume roles unavailable"))?
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .ok_or_else(|| invalid_native("Unknown APFS role representation"))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    return Ok(Volume {
                        device: device.into(),
                        uuid: info_uuid,
                        container_uuid: uuid(
                            container["APFSContainerUUID"]
                                .as_str()
                                .ok_or_else(|| invalid_native("Container UUID unavailable"))?,
                        )?,
                        roles,
                        filesystem: filesystem.to_ascii_lowercase(),
                    });
                }
            }
        }
    }
    Err(invalid_native(
        "Unable to bind the exact APFS base volume to its container and roles",
    ))
}
pub(crate) fn parse_snapshots(value: &Value) -> Result<Vec<Snapshot>> {
    let rows = value["Snapshots"]
        .as_array()
        .or_else(|| value["APFSSnapshots"].as_array())
        .ok_or_else(|| {
            invalid_native("Snapshot list is missing; absence is not an empty inventory")
        })?;
    if rows.len() > 100_000 {
        return Err(ApiError::new(
            "OUTPUT_LIMIT",
            "Snapshot inventory exceeds resource bound",
            8,
        ));
    }
    let mut ids = std::collections::HashSet::new();
    let mut snapshots = vec![];
    for row in rows {
        let id = uuid(
            row["SnapshotUUID"]
                .as_str()
                .ok_or_else(|| invalid_native("Snapshot UUID missing"))?,
        )?;
        if !ids.insert(id.clone()) {
            return Err(invalid_native("Duplicate snapshot UUID"));
        }
        let name = row["Name"]
            .as_str()
            .or_else(|| row["SnapshotName"].as_str())
            .ok_or_else(|| invalid_native("Snapshot name missing"))?;
        let xid = row["XID"]
            .as_u64()
            .or_else(|| row["SnapshotXID"].as_u64())
            .ok_or_else(|| invalid_native("Snapshot transaction identity missing"))?;
        let sealed = match row.get("Sealed") {
            Some(Value::Bool(value)) => Some(*value),
            Some(Value::Null) | None => None,
            Some(_) => return Err(invalid_native("Unknown sealed status representation")),
        };
        snapshots.push(Snapshot {
            uuid: id,
            name: name.into(),
            xid,
            sealed,
            purgeable: row["Purgeable"].as_bool(),
        });
    }
    snapshots.sort_by(|a, b| a.uuid.cmp(&b.uuid));
    Ok(snapshots)
}
pub(crate) fn eligible(volume: &Volume, snapshot: &Snapshot) -> Result<()> {
    if volume
        .roles
        .iter()
        .any(|role| !matches!(role.to_ascii_lowercase().as_str(), "data"))
    {
        return Err(ApiError::new(
            "PROTECTED_RESOURCE",
            "Only data/unroled APFS volumes support snapshot deletion; system/recovery/preboot/VM roles are protected",
            4,
        ));
    }
    let name = snapshot.name.to_ascii_lowercase();
    if snapshot.sealed == Some(true)
        || name.starts_with("com.apple.os.update")
        || name.starts_with("com.apple.bless")
        || name.contains("os-update")
        || name.contains("os_update")
    {
        return Err(ApiError::new(
            "PROTECTED_RESOURCE",
            "Sealed and OS-update/boot snapshots cannot be removed",
            4,
        ));
    }
    Ok(())
}
pub(crate) fn base_volume_device(info: &Value) -> Result<Option<String>> {
    if info["APFSSnapshot"] != true {
        return Ok(None);
    }
    let snapshot_uuid = uuid(
        info["APFSSnapshotUUID"]
            .as_str()
            .ok_or_else(|| invalid_native("Mounted snapshot UUID missing"))?,
    )?;
    if info["VolumeUUID"]
        .as_str()
        .and_then(|id| uuid(id).ok())
        .as_deref()
        != Some(&snapshot_uuid)
    {
        return Err(invalid_native(
            "Mounted snapshot volume identity is inconsistent",
        ));
    }
    let device = info["DeviceIdentifier"]
        .as_str()
        .ok_or_else(|| invalid_native("Mounted snapshot device missing"))?;
    volume_argument(device)?;
    if device.matches('s').count() != 3 {
        // disk prefix contains one s, followed by volume and snapshot separators.
        return Err(invalid_native(
            "Mounted snapshot device has unsupported shape",
        ));
    }
    Ok(Some(
        device
            .rsplit_once('s')
            .ok_or_else(|| invalid_native("Missing snapshot device parent"))?
            .0
            .to_owned(),
    ))
}
fn read_volume(volume: &str) -> Result<Volume> {
    volume_argument(volume)?;
    let mut info = command::plist(&["info".into(), "-plist".into(), volume.into()])?;
    if let Some(base) = base_volume_device(&info)? {
        info = command::plist(&["info".into(), "-plist".into(), base.clone()])?;
        if info["DeviceIdentifier"] != base || info["APFSSnapshot"] == true {
            return Err(invalid_native(
                "Base volume lookup did not resolve authoritative identity",
            ));
        }
    }
    let containers = command::plist(&["apfs".into(), "list".into(), "-plist".into()])?;
    parse_volume(&info, &containers)
}
fn read_snapshots(volume: &str) -> Result<Vec<Snapshot>> {
    parse_snapshots(&command::plist(&[
        "apfs".into(),
        "listSnapshots".into(),
        "-plist".into(),
        volume.into(),
    ])?)
}
pub(crate) fn inspect(volume: &str, limit: usize) -> Result<Value> {
    let v = read_volume(volume)?;
    let all = read_snapshots(volume)?;
    let total = all.len();
    let items=all.into_iter().take(limit).map(|s|{let eligibility=eligible(&v,&s);json!({"snapshot":s,"delete_availability":if eligibility.is_ok(){"requires_plan_and_disk_ownership"}else{"protected"},"reason":eligibility.err()})}).collect::<Vec<_>>();
    Ok(
        json!({"volume":v,"items":items,"total":total,"coverage":if total>limit{"partial"}else{"complete"},"truncated":total>limit,"observed_at":macctl_core::now(),"reclaimable_bytes":null,"privilege_status":"not_elevated; diskutil verifies disk ownership at execution"}),
    )
}
pub(crate) fn prepare(volume: &str, id: &str) -> Result<ActionSpec> {
    let id = uuid(id)?;
    let v = read_volume(volume)?;
    let snapshot = read_snapshots(&v.device)?
        .into_iter()
        .find(|s| s.uuid == id)
        .ok_or_else(|| {
            ApiError::new(
                "NOT_FOUND",
                "Snapshot UUID not present on selected volume",
                2,
            )
        })?;
    eligible(&v, &snapshot)?;
    Ok(ActionSpec {
        id: new_id("a"),
        kind: "snapshots.delete".into(),
        params: to_value(Params {
            volume: v.device.clone(),
            uuid: id,
        })?,
        expected: json!({"volume":v,"snapshot":snapshot,"estimated_bytes_status":"unknown","reclaimable_bytes":null}),
        irreversible: true,
        estimated_bytes: 0,
    })
}
fn expected(a: &ActionSpec) -> Result<(Params, Volume, Snapshot)> {
    let p: Params = decode(a.params.clone())?;
    let v: Volume = decode(a.expected["volume"].clone())?;
    let s: Snapshot = decode(a.expected["snapshot"].clone())?;
    if p.volume != v.device || p.uuid != s.uuid || !a.irreversible {
        return Err(ApiError::invalid("Malformed snapshot action"));
    }
    volume_argument(&p.volume)?;
    uuid(&p.uuid)?;
    Ok((p, v, s))
}
pub(crate) fn validate_observation(
    expected_volume: &Volume,
    expected_snapshot: &Snapshot,
    current_volume: &Volume,
    current_snapshots: &[Snapshot],
) -> Result<()> {
    if current_volume != expected_volume {
        return Err(stale("APFS volume identity changed"));
    }
    let current = current_snapshots
        .iter()
        .find(|x| x.uuid == expected_snapshot.uuid)
        .ok_or_else(|| stale("Selected snapshot disappeared"))?;
    if current != expected_snapshot {
        return Err(stale("Snapshot identity or flags changed"));
    }
    eligible(current_volume, current)
}
pub(crate) fn validate(a: &ActionSpec) -> Result<()> {
    let (p, volume, snapshot) = expected(a)?;
    validate_observation(
        &volume,
        &snapshot,
        &read_volume(&p.volume)?,
        &read_snapshots(&p.volume)?,
    )
}
pub(crate) fn execute(a: &ActionSpec) -> Result<Value> {
    validate(a)?;
    let (p, _, _) = expected(a)?;
    command::diskutil(
        &[
            "apfs".into(),
            "deleteSnapshot".into(),
            p.volume.clone(),
            "-uuid".into(),
            p.uuid.clone(),
            "-wait".into(),
        ],
        Duration::from_secs(30),
    )?;
    let outcome = reconcile(a, None)?;
    if outcome["state"] != "completed" {
        return Err(ApiError::new(
            "VERIFICATION_PENDING",
            "Snapshot removal is not yet verified; reconcile operation without replay",
            6,
        ));
    }
    Ok(
        json!({"state":"completed","volume":a.expected["volume"],"snapshot_uuid":p.uuid,"verified_at":macctl_core::now(),"bytes_deleted_logical":null,"reclaimable_bytes":null}),
    )
}
pub(crate) fn reconcile(a: &ActionSpec, _receipt: Option<&Value>) -> Result<Value> {
    let (p, v, _) = expected(a)?;
    if read_volume(&p.volume)? != v {
        return Ok(json!({"state":"uncertain","reason":"Volume identity changed"}));
    }
    let current = read_snapshots(&p.volume)?;
    if current.iter().any(|s| s.uuid == p.uuid) {
        Ok(
            json!({"state":"uncertain","reason":"Snapshot still exists; deletion might be queued or failed, never replay automatically"}),
        )
    } else {
        Ok(
            json!({"state":"completed","receipt":{"state":"completed","snapshot_uuid":p.uuid,"volume":v,"attribution":"postcondition_only","bytes_deleted_logical":null,"verified_at":macctl_core::now()}}),
        )
    }
}
