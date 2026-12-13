//! Match the exact session marker against a complete Sunshine pending-list snapshot.
use super::management::Device;
use subtle::ConstantTimeEq;

pub(super) fn reserved_name(name: &str) -> bool {
    name.strip_prefix("qz-")
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn matching_device<'a>(
    devices: &'a [Device],
    name: &str,
    previous: Option<&Device>,
) -> Result<Option<&'a Device>, ()> {
    let mut matches = devices
        .iter()
        .filter(|device| bool::from(device.name.as_bytes().ct_eq(name.as_bytes())));
    let Some(device) = matches.next() else {
        return if previous.is_some() {
            Err(())
        } else {
            Ok(None)
        };
    };
    if matches.next().is_some()
        || device.address != "127.0.0.1"
        || device.id.len() != 32
        || !device.id.bytes().all(|b| b.is_ascii_hexdigit())
        || previous.is_some_and(|previous| previous.id != device.id)
    {
        return Err(());
    }
    Ok(Some(device))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "qz-0423456789abcdef0123456789abcdef";

    fn device(id: &str, name: &str, address: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            address: address.into(),
        }
    }

    #[test]
    fn matches_only_a_unique_loopback_request_with_the_same_id() {
        let id = "0123456789abcdef0123456789abcdef";
        let other = "1123456789abcdef0123456789abcdef";
        let expected = device(id, TOKEN, "127.0.0.1");
        assert!(reserved_name(TOKEN));
        assert!(
            matching_device(&[device(id, "roth", "127.0.0.1")], TOKEN, None)
                .unwrap()
                .is_none()
        );
        assert!(matching_device(&[expected.clone()], TOKEN, Some(&expected))
            .unwrap()
            .is_some());
        assert!(
            matching_device(&[device(other, TOKEN, "127.0.0.1")], TOKEN, Some(&expected)).is_err()
        );
        assert!(matching_device(&[device(id, TOKEN, "192.0.2.1")], TOKEN, None).is_err());
        assert!(matching_device(&[device("invalid", TOKEN, "127.0.0.1")], TOKEN, None).is_err());
        assert!(matching_device(&[expected.clone(), expected.clone()], TOKEN, None).is_err());
        assert!(matching_device(&[], TOKEN, Some(&expected)).is_err());
    }
}
