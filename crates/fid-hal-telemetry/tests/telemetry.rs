#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Integration tests for `fid-hal-telemetry` (Wave 8.2):
//! - MTConnect v2.x Devices & Streams XML decoding over `fid-xml`, exact SI normalization,
//!   explicit `UNAVAILABLE` preservation, and XXE/DOCTYPE/XInclude defense
//! - OPC UA Part 6 binary transport framing, `NodeId`/`Variant`/`DataValue` round-trip,
//!   FILETIME timestamps, `StatusCode` control gating, and hostile binary frame rejection
//! - OPC UA PubSub JSON (`fid.opcua-telemetry/1`) bounded decoding
//! - Unified `D0` SHA-256 hash-chain replay log, `C6` single-pass escaping, tamper detection,
//!   and verified `fid-pkg` Result Package export

use fid_hal_idl::units::{Quantity, SiUnit, TimeSource};
use fid_hal_telemetry::{
    decode_mtconnect_devices, decode_mtconnect_streams, decode_opcua_pubsub_json, decode_opcua_telemetry_frame,
    encode_opcua_telemetry_frame, parse_rfc3339_ns, ConditionLevel, DerivedSiUnit, MtConnectObservation, NodeId,
    OpcDataValue, OpcStatusCode, OpcTelemetryItem, OpcTelemetryMessage, OpcVariant, SampleReading, SampleValue,
    StatusSeverity, TelemetryError, TelemetryExportMetadata, TelemetryPayload, TelemetryProtocol, TelemetryQuality,
    TelemetryReplayLog, TelemetrySource, TELEMETRY_DETERMINISM, TELEMETRY_SIDE_EFFECT,
};
use fid_io_reg::UntrustedText;
use fid_pkg::reader::PackageReader;
use fid_types::{Determinism, Digest, SideEffect};
use fid_uuid::Uuid;

const SAMPLE_DEVICES_XML: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<MTConnectDevices xmlns="urn:mtconnect.org:MTConnectDevices:2.2">
  <Header creationTime="2026-12-25T01:00:00Z" sender="cmm-cell-01" instanceId="1001" version="2.2.0" bufferSize="131072"/>
  <Devices>
    <Device id="dev1" name="CMM_BRIDGE_01" uuid="cell-cmm-uuid-01">
      <DataItems>
        <DataItem id="avail" category="EVENT" type="AVAILABILITY"/>
      </DataItems>
      <Components>
        <Axes id="axes1" name="Axes">
          <Components>
            <Linear id="x1" name="X">
              <DataItems>
                <DataItem id="x_pos" name="Xpos" category="SAMPLE" type="POSITION" subType="ACTUAL" units="MILLIMETER"/>
                <DataItem id="x_feed" name="Xfeed" category="SAMPLE" type="AXIS_FEEDRATE" units="MILLIMETER/SECOND"/>
              </DataItems>
            </Linear>
            <Rotary id="c1" name="C">
              <DataItems>
                <DataItem id="c_ang" name="Cang" category="SAMPLE" type="ANGLE" subType="ACTUAL" units="DEGREE"/>
                <DataItem id="sp_rpm" name="Srpm" category="SAMPLE" type="ROTARY_VELOCITY" units="REVOLUTION/MINUTE"/>
              </DataItems>
            </Rotary>
          </Components>
        </Axes>
        <Systems id="sys1" name="Systems">
          <Components>
            <Environmental id="env1" name="LabEnv">
              <DataItems>
                <DataItem id="temp_c" name="GraniteTemp" category="SAMPLE" type="TEMPERATURE" units="CELSIUS"/>
                <DataItem id="air_p" name="BearingPressure" category="SAMPLE" type="PRESSURE" units="KILOPASCAL"/>
                <DataItem id="probe_raw" name="RawCounts" category="SAMPLE" type="DISPLACEMENT"/>
                <DataItem id="z_unavail" name="Zpos" category="SAMPLE" type="POSITION" units="MILLIMETER"/>
                <DataItem id="exec" name="Execution" category="EVENT" type="EXECUTION"/>
                <DataItem id="estop" name="EStop" category="EVENT" type="EMERGENCY_STOP"/>
                <DataItem id="cond_temp" name="TempCond" category="CONDITION" type="TEMPERATURE"/>
              </DataItems>
            </Environmental>
          </Components>
        </Systems>
      </Components>
    </Device>
  </Devices>
</MTConnectDevices>"#;

const SAMPLE_STREAMS_XML: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<MTConnectStreams xmlns="urn:mtconnect.org:MTConnectStreams:2.2">
  <Header creationTime="2026-12-25T01:05:00Z" sender="cmm-cell-01" instanceId="1001" version="2.2.0" bufferSize="131072" nextSequence="20" firstSequence="1" lastSequence="19"/>
  <Streams>
    <DeviceStream name="CMM_BRIDGE_01" uuid="cell-cmm-uuid-01">
      <ComponentStream component="Linear" componentId="x1" name="X">
        <Samples>
          <Position dataItemId="x_pos" timestamp="2026-12-25T01:04:59.100000Z" sequence="10" subType="ACTUAL">350.0</Position>
          <AxisFeedrate dataItemId="x_feed" timestamp="2026-12-25T01:04:59.200000Z" sequence="11">120.0</AxisFeedrate>
        </Samples>
      </ComponentStream>
      <ComponentStream component="Rotary" componentId="c1" name="C">
        <Samples>
          <Angle dataItemId="c_ang" timestamp="2026-12-25T01:04:59.300000Z" sequence="12" subType="ACTUAL">90.0</Angle>
          <RotaryVelocity dataItemId="sp_rpm" timestamp="2026-12-25T01:04:59.400000Z" sequence="13">6000.0</RotaryVelocity>
        </Samples>
      </ComponentStream>
      <ComponentStream component="Environmental" componentId="env1" name="LabEnv">
        <Samples>
          <Temperature dataItemId="temp_c" timestamp="2026-12-25T01:04:59.500000Z" sequence="14">20.0</Temperature>
          <Pressure dataItemId="air_p" timestamp="2026-12-25T01:04:59.600000Z" sequence="15">250.0</Pressure>
          <Displacement dataItemId="probe_raw" timestamp="2026-12-25T01:04:59.650000Z" sequence="16">42.5</Displacement>
          <Position dataItemId="z_unavail" timestamp="2026-12-25T01:04:59.700000Z" sequence="17">UNAVAILABLE</Position>
        </Samples>
        <Events>
          <Execution dataItemId="exec" timestamp="2026-12-25T01:04:59.800000Z" sequence="18">ACTIVE</Execution>
          <EmergencyStop dataItemId="estop" timestamp="2026-12-25T01:04:59.850000Z" sequence="19">ARMED</EmergencyStop>
        </Events>
        <Conditions>
          <Warning dataItemId="cond_temp" timestamp="2026-12-25T01:04:59.900000Z" sequence="19" type="TEMPERATURE" nativeCode="T402" nativeSeverity="WARN">Granite gradient +0.35 K</Warning>
        </Conditions>
      </ComponentStream>
    </DeviceStream>
  </Streams>
</MTConnectStreams>"#;

#[test]
fn mtconnect_v2_devices_and_streams_si_normalization_and_unavailable() {
    assert_eq!(TELEMETRY_DETERMINISM, Determinism::D0);
    assert_eq!(TELEMETRY_SIDE_EFFECT, SideEffect::R0);

    let devices = decode_mtconnect_devices(SAMPLE_DEVICES_XML).expect("decode devices");
    assert_eq!(devices.data_items.len(), 12);
    assert_eq!(devices.units_for("x_pos"), Some("MILLIMETER"));
    assert_eq!(devices.units_for("temp_c"), Some("CELSIUS"));
    assert_eq!(devices.units_for("probe_raw"), None);

    let streams = decode_mtconnect_streams(SAMPLE_STREAMS_XML, Some(&devices), Some(10)).expect("decode streams");
    assert_eq!(streams.header.next_sequence, Some(20));
    assert_eq!(streams.observations.len(), 11);

    // Exact decimal SI normalization: 350.0 / 1000.0 == 0.35 bit-exactly (no 1e-3 drift).
    match &streams.observations[0] {
        MtConnectObservation::Sample(s) => {
            assert_eq!(s.sequence, 10);
            assert_eq!(s.source_unit.as_deref(), Some("MILLIMETER"));
            assert_eq!(s.reading, SampleReading::Value(SampleValue::Si(Quantity::new(0.35, SiUnit::Metre).unwrap())));
        }
        other => panic!("expected Sample, got {other:?}"),
    }

    // Derived SI: 120.0 mm/s -> 0.12 m/s
    match &streams.observations[1] {
        MtConnectObservation::Sample(s) => {
            assert_eq!(
                s.reading,
                SampleReading::Value(SampleValue::Derived { value: 0.12, unit: DerivedSiUnit::MetrePerSecond })
            );
        }
        other => panic!("expected Sample, got {other:?}"),
    }

    // Angle: 90 deg -> PI / 2 rad
    match &streams.observations[2] {
        MtConnectObservation::Sample(s) => match s.reading {
            SampleReading::Value(SampleValue::Si(q)) => {
                assert_eq!(q.unit(), SiUnit::Radian);
                assert!((q.value() - core::f64::consts::FRAC_PI_2).abs() <= 1e-15);
            }
            other => panic!("expected SI radian, got {other:?}"),
        },
        other => panic!("expected Sample, got {other:?}"),
    }

    // Rotary speed: 6000 rpm -> 200*PI rad/s
    match &streams.observations[3] {
        MtConnectObservation::Sample(s) => match s.reading {
            SampleReading::Value(SampleValue::Derived { value, unit }) => {
                assert_eq!(unit, DerivedSiUnit::RadianPerSecond);
                assert!((value - 200.0 * core::f64::consts::PI).abs() <= 1e-12);
            }
            other => panic!("expected Derived rad/s, got {other:?}"),
        },
        other => panic!("expected Sample, got {other:?}"),
    }

    // Temperature: 20.0 C -> 293.15 K
    match &streams.observations[4] {
        MtConnectObservation::Sample(s) => {
            assert_eq!(
                s.reading,
                SampleReading::Value(SampleValue::Si(Quantity::new(293.15, SiUnit::Kelvin).unwrap()))
            );
        }
        other => panic!("expected Sample, got {other:?}"),
    }

    // Pressure: 250 kPa -> 250_000 Pa
    match &streams.observations[5] {
        MtConnectObservation::Sample(s) => {
            assert_eq!(
                s.reading,
                SampleReading::Value(SampleValue::Si(Quantity::new(250_000.0, SiUnit::Pascal).unwrap()))
            );
        }
        other => panic!("expected Sample, got {other:?}"),
    }

    // Untyped raw numeric preserved as Raw (never silently labeled metres).
    match &streams.observations[6] {
        MtConnectObservation::Sample(s) => {
            assert_eq!(s.reading, SampleReading::Value(SampleValue::Raw { value: 42.5 }));
        }
        other => panic!("expected Sample, got {other:?}"),
    }

    // Explicit UNAVAILABLE sentinel never coerced to 0.0.
    match &streams.observations[7] {
        MtConnectObservation::Sample(s) => {
            assert_eq!(s.reading, SampleReading::Unavailable);
        }
        other => panic!("expected Sample, got {other:?}"),
    }

    // Condition Warning preserved with nativeCode.
    match &streams.observations[10] {
        MtConnectObservation::Condition(c) => {
            assert_eq!(c.level, ConditionLevel::Warning);
            assert_eq!(c.native_code.as_ref().map(|t| t.as_display().to_string()).as_deref(), Some("T402"));
        }
        other => panic!("expected Condition, got {other:?}"),
    }

    // Sequence regression against previous nextSequence=20 fails closed!
    let err = decode_mtconnect_streams(SAMPLE_STREAMS_XML, Some(&devices), Some(20)).unwrap_err();
    assert_eq!(err.code(), "sequence_regression");
}

#[test]
fn mtconnect_hostile_xml_xxe_dtd_xinclude_and_bad_values_fail_closed() {
    // 1. XXE external entity attack rejected at DOCTYPE before resolution.
    let xxe = br#"<?xml version="1.0"?>
<!DOCTYPE foo [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/></MTConnectStreams>"#;
    let err = decode_mtconnect_streams(xxe, None, None).unwrap_err();
    assert_eq!(err.code(), "xml_forbidden_construct");

    // 2. Billion laughs entity expansion rejected.
    let laughs = br#"<?xml version="1.0"?>
<!DOCTYPE lolz [ <!ENTITY lol "lol"> <!ENTITY lol2 "&lol;&lol;&lol;"> ]>
<MTConnectDevices><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2"/></MTConnectDevices>"#;
    let err = decode_mtconnect_devices(laughs).unwrap_err();
    assert_eq!(err.code(), "xml_forbidden_construct");

    // 3. XInclude rejected.
    let xinc = br#"<?xml version="1.0"?>
<MTConnectStreams xmlns:xi="http://www.w3.org/2001/XInclude">
  <Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/>
  <xi:include href="file:///etc/passwd"/>
</MTConnectStreams>"#;
    let err = decode_mtconnect_streams(xinc, None, None).unwrap_err();
    assert_eq!(err.code(), "xml_forbidden_construct");

    // 4. NaN sample, empty sample, unknown unit, below absolute zero, duplicate Header,
    //    per-item sequence regression, and nested element inside scalar sample.
    let hostile_cases: &[(&[u8], &str)] = &[
        (
            br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples><Position dataItemId="p" timestamp="2026-12-25T00:00:00Z" sequence="1" units="MILLIMETER">NaN</Position></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
            "invalid_number",
        ),
        (
            br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples><Position dataItemId="p" timestamp="2026-12-25T00:00:00Z" sequence="1" units="MILLIMETER">   </Position></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
            "invalid_number",
        ),
        (
            br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples><Position dataItemId="p" timestamp="2026-12-25T00:00:00Z" sequence="1" units="FURLONG">1.0</Position></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
            "unsupported_unit",
        ),
        (
            br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Environmental" componentId="e"><Samples><Temperature dataItemId="t" timestamp="2026-12-25T00:00:00Z" sequence="1" units="CELSIUS">-300.0</Temperature></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
            "invalid_number",
        ),
        (
            br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="5" firstSequence="1" lastSequence="4"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples><Position dataItemId="p" timestamp="2026-12-25T00:00:00Z" sequence="4" units="MILLIMETER">1.0</Position><Position dataItemId="p" timestamp="2026-12-25T00:00:01Z" sequence="3" units="MILLIMETER">2.0</Position></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
            "sequence_regression",
        ),
        (
            br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/></MTConnectStreams>"#,
            "protocol_violation",
        ),
        (
            br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples><Position dataItemId="p" timestamp="2026-12-25T00:00:00Z" sequence="1"><Entry>1.0</Entry></Position></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
            "protocol_violation",
        ),
        (br#"<NotMtConnect/>"#, "protocol_violation"),
    ];

    for (idx, (xml, expected_code)) in hostile_cases.iter().enumerate() {
        let err = decode_mtconnect_streams(xml, None, None).unwrap_err();
        assert_eq!(err.code(), *expected_code, "case {idx} failed with {err:?}");
    }
}

#[test]
fn opcua_part6_binary_and_pubsub_json_round_trip_and_hostile_frames() {
    let ts_src = parse_rfc3339_ns("2026-12-25T01:10:00.250000Z").expect("ts_src");
    let ts_srv = parse_rfc3339_ns("2026-12-25T01:10:00.251000Z").expect("ts_srv");

    let msg = OpcTelemetryMessage {
        channel_id: 7,
        token_id: 42,
        sequence_number: 108,
        request_id: 9,
        items: vec![
            OpcTelemetryItem {
                node_id: NodeId::Numeric { namespace: 0, id: 42 }, // TwoByte
                data_value: OpcDataValue {
                    value: Some(OpcVariant::Double(20.025)),
                    status_code: OpcStatusCode::GOOD,
                    source_timestamp_ns: Some(ts_src),
                    server_timestamp_ns: Some(ts_srv),
                    source_picoseconds: Some(500),
                    server_picoseconds: Some(250),
                },
                unit_hint: None,
            },
            OpcTelemetryItem {
                node_id: NodeId::Numeric { namespace: 2, id: 4_001 }, // FourByte
                data_value: OpcDataValue {
                    value: Some(OpcVariant::DoubleArray(vec![0.001, -0.002, 0.003])),
                    status_code: OpcStatusCode::UNCERTAIN_SENSOR_NOT_ACCURATE,
                    source_timestamp_ns: Some(ts_src),
                    server_timestamp_ns: None,
                    source_picoseconds: None,
                    server_picoseconds: None,
                },
                unit_hint: None,
            },
            OpcTelemetryItem {
                node_id: NodeId::Numeric { namespace: 300, id: 900_001 }, // Full Numeric
                data_value: OpcDataValue {
                    value: Some(OpcVariant::Int32Array(vec![10, -20, 30])),
                    status_code: OpcStatusCode::BAD_SENSOR_FAILURE,
                    source_timestamp_ns: None,
                    server_timestamp_ns: Some(ts_srv),
                    source_picoseconds: None,
                    server_picoseconds: None,
                },
                unit_hint: None,
            },
            OpcTelemetryItem {
                node_id: NodeId::String { namespace: 3, id: UntrustedText::new("Cell1.ProbeHead.Status") },
                data_value: OpcDataValue {
                    value: Some(OpcVariant::String(Some(UntrustedText::new("READY")))),
                    status_code: OpcStatusCode::GOOD,
                    source_timestamp_ns: Some(ts_src),
                    server_timestamp_ns: None,
                    source_picoseconds: None,
                    server_picoseconds: None,
                },
                unit_hint: None,
            },
            OpcTelemetryItem {
                node_id: NodeId::Guid { namespace: 4, bytes: [0xAB; 16] },
                data_value: OpcDataValue {
                    value: Some(OpcVariant::Boolean(true)),
                    status_code: OpcStatusCode(0xC000_0001), // reserved top bits -> Bad fail-closed
                    source_timestamp_ns: None,
                    server_timestamp_ns: None,
                    source_picoseconds: None,
                    server_picoseconds: None,
                },
                unit_hint: None,
            },
            OpcTelemetryItem {
                node_id: NodeId::ByteString { namespace: 5, bytes: vec![0xDE, 0xAD, 0xBE, 0xEF] },
                data_value: OpcDataValue {
                    value: Some(OpcVariant::Int64(-123_456_789_012)),
                    status_code: OpcStatusCode::GOOD,
                    source_timestamp_ns: None,
                    server_timestamp_ns: None,
                    source_picoseconds: None,
                    server_picoseconds: None,
                },
                unit_hint: None,
            },
        ],
    };

    let wire = encode_opcua_telemetry_frame(&msg).expect("encode OPC UA MSG/F");
    let decoded = decode_opcua_telemetry_frame(&wire).expect("decode OPC UA MSG/F");
    assert_eq!(decoded, msg);
    assert_eq!(decoded.items[0].data_value.status_code.severity(), StatusSeverity::Good);
    assert!(decoded.items[0].data_value.status_code.is_usable_for_control());
    assert_eq!(decoded.items[1].data_value.status_code.severity(), StatusSeverity::Uncertain);
    assert!(!decoded.items[1].data_value.status_code.is_usable_for_control());
    assert_eq!(decoded.items[2].data_value.status_code.severity(), StatusSeverity::Bad);
    assert_eq!(decoded.items[4].data_value.status_code.severity(), StatusSeverity::Bad);

    // Hostile binary frames fail closed.
    assert_eq!(decode_opcua_telemetry_frame(&wire[..7]).unwrap_err().code(), "truncated_frame");
    let mut with_trailing = wire.clone();
    with_trailing.push(0x00);
    assert_eq!(decode_opcua_telemetry_frame(&with_trailing).unwrap_err().code(), "invalid_wire_encoding");

    let mut wrong_kind = wire.clone();
    wrong_kind[0..3].copy_from_slice(b"HEL");
    assert_eq!(decode_opcua_telemetry_frame(&wrong_kind).unwrap_err().code(), "protocol_violation");

    // Inject raw IEEE-754 NaN into a 1-item MSG/F binary frame.
    let mut nan_frame = Vec::new();
    nan_frame.extend_from_slice(b"MSGF");
    nan_frame.extend_from_slice(&0u32.to_le_bytes()); // size placeholder
    nan_frame.extend_from_slice(&1u32.to_le_bytes()); // channel
    nan_frame.extend_from_slice(&1u32.to_le_bytes()); // token
    nan_frame.extend_from_slice(&1u32.to_le_bytes()); // seq
    nan_frame.extend_from_slice(&1u32.to_le_bytes()); // req
    nan_frame.extend_from_slice(&1u32.to_le_bytes()); // item_count = 1
    nan_frame.extend_from_slice(&[0x00, 0x01]); // TwoByte NodeId(0, 1)
    nan_frame.push(0x01); // DataValue mask = Value only
    nan_frame.push(11); // Variant Double
    nan_frame.extend_from_slice(&f64::NAN.to_bits().to_le_bytes());
    let sz = (nan_frame.len() as u32).to_le_bytes();
    nan_frame[4..8].copy_from_slice(&sz);
    assert_eq!(decode_opcua_telemetry_frame(&nan_frame).unwrap_err().code(), "invalid_wire_encoding");

    // Picoseconds without timestamp fails closed on both encode and decode.
    let bad_ps = OpcTelemetryMessage {
        channel_id: 1,
        token_id: 1,
        sequence_number: 1,
        request_id: 1,
        items: vec![OpcTelemetryItem {
            node_id: NodeId::Numeric { namespace: 0, id: 1 },
            data_value: OpcDataValue {
                value: None,
                status_code: OpcStatusCode::GOOD,
                source_timestamp_ns: None,
                server_timestamp_ns: None,
                source_picoseconds: Some(100),
                server_picoseconds: None,
            },
            unit_hint: None,
        }],
    };
    assert_eq!(encode_opcua_telemetry_frame(&bad_ps).unwrap_err().code(), "invalid_wire_encoding");

    // OPC UA PubSub JSON valid + hostile checks.
    let pubsub_json = br#"{
        "schema": "fid.opcua-telemetry/1",
        "publisher_id": "plc-cell-01",
        "sequence": 77,
        "timestamp": "2026-12-25T01:12:00Z",
        "items": [
            {
                "node_id": "ns=2;s=LaserTracker.AirTemp",
                "status_code": 0,
                "source_timestamp": "2026-12-25T01:11:59.500Z",
                "unit": "CELSIUS",
                "value": 20.0
            },
            {
                "node_id": "ns=2;s=BrokenSensor.Temp",
                "status_code": 2156724224,
                "source_timestamp": "2026-12-25T01:11:59.600Z",
                "unit": "CELSIUS",
                "value": -999.0
            },
            {
                "node_id": "ns=2;i=500",
                "status_code": 1083375616,
                "source_timestamp": "2026-12-25T01:11:59.700Z",
                "unit": "MILLIMETER",
                "value": 12.5
            }
        ]
    }"#;
    let batch = decode_opcua_pubsub_json(pubsub_json).expect("decode PubSub JSON");
    assert_eq!(batch.sequence, 77);
    assert_eq!(batch.items.len(), 3);
    assert_eq!(batch.items[0].data_value.status_code, OpcStatusCode::GOOD);
    assert_eq!(batch.items[1].data_value.status_code, OpcStatusCode::BAD_SENSOR_FAILURE);
    assert_eq!(batch.items[2].data_value.status_code, OpcStatusCode::UNCERTAIN_SENSOR_NOT_ACCURATE);

    // Duplicate key rejected by fid-canon; unknown field rejected by closed schema.
    let dup_json = br#"{"schema":"fid.opcua-telemetry/1","schema":"fid.opcua-telemetry/1","publisher_id":"p","sequence":1,"timestamp":"2026-12-25T01:00:00Z","items":[]}"#;
    assert_eq!(decode_opcua_pubsub_json(dup_json).unwrap_err().code(), "duplicate_key");
    let extra_json = br#"{"schema":"fid.opcua-telemetry/1","publisher_id":"p","sequence":1,"timestamp":"2026-12-25T01:00:00Z","items":[],"evil":true}"#;
    assert_eq!(decode_opcua_pubsub_json(extra_json).unwrap_err().code(), "protocol_violation");
}

#[test]
fn replay_hash_chain_d0_determinism_tamper_detection_c6_and_fid_pkg() {
    let cell_id = Uuid::from_bytes([0x11; 16]);
    let session_id = Uuid::from_bytes([0x22; 16]);
    let devices = decode_mtconnect_devices(SAMPLE_DEVICES_XML).expect("devices");
    let streams = decode_mtconnect_streams(SAMPLE_STREAMS_XML, Some(&devices), Some(10)).expect("streams");

    // Include C6 adversarial bidi override + ANSI escape in OPC UA string NodeId & endpoint.
    let ts_src = parse_rfc3339_ns("2026-12-25T01:10:00Z").expect("ts_src");
    let opc_msg = OpcTelemetryMessage {
        channel_id: 1,
        token_id: 2,
        sequence_number: 5,
        request_id: 3,
        items: vec![OpcTelemetryItem {
            node_id: NodeId::String { namespace: 2, id: UntrustedText::new("AxisX\u{202E}evil\x1b[31m") },
            data_value: OpcDataValue {
                value: Some(OpcVariant::Double(1.25)),
                status_code: OpcStatusCode::GOOD,
                source_timestamp_ns: Some(ts_src),
                server_timestamp_ns: None,
                source_picoseconds: None,
                server_picoseconds: None,
            },
            unit_hint: None,
        }],
    };

    let pubsub_json = br#"{
        "schema": "fid.opcua-telemetry/1",
        "publisher_id": "plc-thermal-01",
        "sequence": 9,
        "timestamp": "2026-12-25T01:12:00Z",
        "items": [
            {
                "node_id": "ns=2;s=PartTemp",
                "status_code": 0,
                "source_timestamp": "2026-12-25T01:11:59Z",
                "unit": "CELSIUS",
                "value": 20.0
            },
            {
                "node_id": "ns=2;s=BrokenTemp",
                "status_code": 2156724224,
                "source_timestamp": "2026-12-25T01:11:59Z",
                "unit": "CELSIUS",
                "value": -999.0
            },
            {
                "node_id": "ns=2;s=DegradedAxis",
                "status_code": 1083375616,
                "source_timestamp": "2026-12-25T01:11:59Z",
                "unit": "MILLIMETER",
                "value": 100.0
            }
        ]
    }"#;
    let pubsub = decode_opcua_pubsub_json(pubsub_json).expect("pubsub");

    let build_log = || {
        let mut log = TelemetryReplayLog::new(cell_id, session_id);
        let t1 = parse_rfc3339_ns("2026-12-25T01:05:00Z").expect("t1");
        let t2 = parse_rfc3339_ns("2026-12-25T01:10:01Z").expect("t2");
        let t3 = parse_rfc3339_ns("2026-12-25T01:12:01Z").expect("t3");

        assert_eq!(log.ingest_mtconnect_streams(&streams, t1, TimeSource::Ptp).expect("mtc"), 11);
        assert_eq!(log.ingest_opcua_message(&opc_msg, "opc.tcp://cell\x1b[0m", t2, TimeSource::Ptp).expect("opc"), 1);
        assert_eq!(log.ingest_opcua_pubsub(&pubsub, t3, TimeSource::DeviceClock).expect("pubsub"), 3);
        log
    };

    let mut log_a = build_log();
    let log_b = build_log();

    // 1. D0 bit-exact determinism across independent runs.
    assert_eq!(log_a.genesis_digest(), log_b.genesis_digest());
    assert_eq!(log_a.head_digest(), log_b.head_digest());
    let ver = log_a.verify_chain().expect("verify_chain");
    assert_eq!(ver.entry_count, 15);
    assert_eq!(ver.head_digest, log_b.head_digest());

    // 2. Host clock regression rejected atomically (entry count unchanged!).
    let earlier = parse_rfc3339_ns("2026-12-25T01:00:00Z").expect("earlier");
    let err = log_a.ingest_mtconnect_streams(&streams, earlier, TimeSource::HostReceive).unwrap_err();
    assert_eq!(err.code(), "clock_regression");
    assert_eq!(log_a.entries().len(), 15);

    // 3. Closed-loop safety filter: ONLY Good SI Quantities (4 from MTConnect + 1 Good PartTemp from PubSub = 5).
    //    BrokenTemp (-999 C, Bad), DegradedAxis (100 mm, Uncertain), z_unavail (Unavailable),
    //    probe_raw (RawNumeric), and Derived speeds are strictly excluded!
    let ctrl = log_a.good_control_quantities();
    assert_eq!(ctrl.len(), 5);
    assert!(matches!(&ctrl[0].1, TelemetrySource::MtConnect { .. }));
    assert_eq!(ctrl[0].2, Quantity::new(0.35, SiUnit::Metre).unwrap());
    assert_eq!(ctrl[4].2, Quantity::new(293.15, SiUnit::Kelvin).unwrap());
    assert!(matches!(&ctrl[4].1, TelemetrySource::OpcUa { .. }));

    // Verify broken sensor (-999 C Bad) IS faithfully preserved in audit log as Bad OpcValue.
    assert_eq!(log_a.entries()[13].record.protocol, TelemetryProtocol::OpcUaPubSubJson);
    assert_eq!(log_a.entries()[13].record.quality, TelemetryQuality::Bad);

    // 4. C6 single-pass escaping verified in canonical JSON (no raw bidi/ESC, no double-escape).
    let opc_json_str = std::str::from_utf8(&log_a.entries()[11].canonical_record_json).expect("utf8");
    assert!(!opc_json_str.contains('\u{202E}'));
    assert!(!opc_json_str.contains('\x1b'));
    // In JSON string literals, single `\u{202e}` is encoded as `\\u{202e}` (2 backslashes),
    // whereas double-escaping would produce `\\\\u{202e}` (4 backslashes).
    assert!(opc_json_str.contains("\\\\u{202e}"));
    assert!(!opc_json_str.contains("\\\\\\\\u{202e}"));

    // 5. Deterministic D0 fid-pkg Result Package export + independent PackageReader verification.
    let meta = TelemetryExportMetadata {
        created_by: "fid-hal-telemetry-test".to_owned(),
        profile_digest: Digest::from_bytes([0x33; 32]),
        kernel_manifest_digest: Digest::from_bytes([0x44; 32]),
    };
    let pkg_a = log_a.export_replay_package(&meta).expect("export pkg A");
    let pkg_b = log_b.export_replay_package(&meta).expect("export pkg B");
    assert_eq!(pkg_a.container, pkg_b.container, "fid-pkg ZIP must be D0 byte-identical");

    let mut reader = PackageReader::open(std::io::Cursor::new(&pkg_a.container)).expect("PackageReader::open");
    reader.verify_all().expect("PackageReader::verify_all");

    // 6. Tamper detection: mutating a single quantity value invalidates BOTH verify_chain() AND export!
    log_a.entries_mut_for_tamper_test()[0].record.payload =
        TelemetryPayload::SiQuantity(Quantity::new(0.350001, SiUnit::Metre).unwrap());
    let tamper_err = log_a.verify_chain().unwrap_err();
    assert_eq!(tamper_err, TelemetryError::ChainIntegrity { index: 0, reason: "canonical_json_tampered" });
    assert_eq!(log_a.export_replay_package(&meta).unwrap_err().code(), "chain_integrity");
}

#[test]
fn d052_hardening_regressions_cover_all_blockers_and_edge_cases() {
    // B1: UNAVAILABLE sample with unknown/C6-hostile units fails closed upfront.
    let unavail_bad_unit = concat!(
        r#"<MTConnectStreams>"#,
        r#"<Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/>"#,
        r#"<Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples>"#,
        "<Position dataItemId=\"p\" timestamp=\"2026-12-25T00:00:00Z\" sequence=\"1\" units=\"FURLONG\u{202E}\">UNAVAILABLE</Position>",
        r#"</Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
    );
    let err = decode_mtconnect_streams(unavail_bad_unit.as_bytes(), None, None).unwrap_err();
    assert_eq!(err.code(), "unsupported_unit");

    // B2: OPC UA PubSub JSON unknown/C6-hostile "unit" fails closed at decode time.
    let bad_pubsub_unit = br#"{
        "schema": "fid.opcua-telemetry/1",
        "publisher_id": "plc-01",
        "sequence": 1,
        "timestamp": "2026-12-25T01:00:00Z",
        "items": [{
            "node_id": "ns=2;i=10",
            "status_code": 0,
            "unit": "BOGUS\u001b[31m\u202e",
            "value": 1.0
        }]
    }"#;
    assert_eq!(decode_opcua_pubsub_json(bad_pubsub_unit).unwrap_err().code(), "unsupported_unit");

    // B3: OPC UA binary DataValue with mask 0x14 (SourceTimestamp | SourcePicoseconds) or 0x28
    //     paired with null Windows FILETIME (0) fails closed.
    for mask in [0x14u8, 0x28u8] {
        let mut frame = Vec::new();
        frame.extend_from_slice(b"MSGF");
        frame.extend_from_slice(&0u32.to_le_bytes());
        frame.extend_from_slice(&1u32.to_le_bytes()); // channel
        frame.extend_from_slice(&1u32.to_le_bytes()); // token
        frame.extend_from_slice(&1u32.to_le_bytes()); // seq
        frame.extend_from_slice(&1u32.to_le_bytes()); // req
        frame.extend_from_slice(&1u32.to_le_bytes()); // item_count
        frame.extend_from_slice(&[0x00, 0x05]); // TwoByte NodeId(0, 5)
        frame.push(mask);
        frame.extend_from_slice(&0i64.to_le_bytes()); // FILETIME = 0 (null)
        frame.extend_from_slice(&500u16.to_le_bytes()); // picoseconds
        let sz = (frame.len() as u32).to_le_bytes();
        frame[4..8].copy_from_slice(&sz);
        assert_eq!(decode_opcua_telemetry_frame(&frame).unwrap_err().code(), "invalid_wire_encoding");
    }

    // B4: Orphan structural elements & bad header/stream ordering fail closed.
    let b4_streams_cases: &[&[u8]] = &[
        // Orphan DeviceStream directly under MTConnectStreams
        br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><DeviceStream name="D" uuid="u"/></MTConnectStreams>"#,
        // Orphan ComponentStream directly under Streams
        br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><ComponentStream component="Linear" componentId="x"/></Streams></MTConnectStreams>"#,
        // Orphan Samples directly under DeviceStream
        br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><DeviceStream name="D" uuid="u"><Samples/></DeviceStream></Streams></MTConnectStreams>"#,
        // Duplicate Streams
        br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams/><Streams/></MTConnectStreams>"#,
        // Streams before Header
        br#"<MTConnectStreams><Streams/><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/></MTConnectStreams>"#,
        // Observation sequence outside Header [firstSequence..=lastSequence]
        br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="10" firstSequence="5" lastSequence="9"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples><Position dataItemId="p" timestamp="2026-12-25T00:00:00Z" sequence="10" units="MILLIMETER">1.0</Position></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
        // Leading '+' on sequence rejected (N5)
        br#"<MTConnectStreams><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="2" firstSequence="1" lastSequence="1"/><Streams><DeviceStream name="D" uuid="u"><ComponentStream component="Linear" componentId="x"><Samples><Position dataItemId="p" timestamp="2026-12-25T00:00:00Z" sequence="+1" units="MILLIMETER">1.0</Position></Samples></ComponentStream></DeviceStream></Streams></MTConnectStreams>"#,
    ];
    for (idx, xml) in b4_streams_cases.iter().enumerate() {
        let err = decode_mtconnect_streams(xml, None, None).unwrap_err();
        assert_eq!(err.code(), "protocol_violation", "b4 streams case {idx} got {err:?}");
    }

    // B4 (Devices): <Device> illegally nested inside <Header> fails closed.
    let device_in_header = br#"<MTConnectDevices><Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2"><Device id="d1" uuid="u1"><DataItems><DataItem id="x" category="SAMPLE" type="POSITION"/></DataItems></Device></Header></MTConnectDevices>"#;
    assert_eq!(decode_mtconnect_devices(device_in_header).unwrap_err().code(), "protocol_violation");

    // B5: encode_opcua_telemetry_frame rejects backslash/control/bidi UntrustedText strings,
    //     while raw-wire hostile bytes decode safely and single-pass C6 escape in TelemetryReplayLog.
    let tainted_msg = OpcTelemetryMessage {
        channel_id: 1,
        token_id: 1,
        sequence_number: 1,
        request_id: 1,
        items: vec![OpcTelemetryItem {
            node_id: NodeId::String { namespace: 2, id: UntrustedText::new(r"Cell1\AxisX") },
            data_value: OpcDataValue {
                value: Some(OpcVariant::Double(1.0)),
                status_code: OpcStatusCode::GOOD,
                source_timestamp_ns: None,
                server_timestamp_ns: None,
                source_picoseconds: None,
                server_picoseconds: None,
            },
            unit_hint: None,
        }],
    };
    assert_eq!(encode_opcua_telemetry_frame(&tainted_msg).unwrap_err().code(), "invalid_wire_encoding");

    // Raw binary frame with C6 hostile bidi + ANSI bytes in NodeId::String & OpcVariant::String + picoseconds folding (N8).
    let raw_id = "AxisX\u{202E}\x1b[31m".as_bytes();
    let raw_val = "FAULT\u{202E}\x07".as_bytes();
    let ts_src = parse_rfc3339_ns("2026-12-25T02:00:00Z").expect("ts_src");
    let ft_src = fid_hal_telemetry::unix_ns_to_filetime(ts_src).expect("ft_src");
    let mut raw_wire = Vec::new();
    raw_wire.extend_from_slice(b"MSGF");
    raw_wire.extend_from_slice(&0u32.to_le_bytes());
    raw_wire.extend_from_slice(&1u32.to_le_bytes()); // channel
    raw_wire.extend_from_slice(&1u32.to_le_bytes()); // token
    raw_wire.extend_from_slice(&1u32.to_le_bytes()); // seq
    raw_wire.extend_from_slice(&1u32.to_le_bytes()); // req
    raw_wire.extend_from_slice(&1u32.to_le_bytes()); // item_count
    raw_wire.push(0x03); // NodeId::String
    raw_wire.extend_from_slice(&2u16.to_le_bytes());
    raw_wire.extend_from_slice(&(raw_id.len() as i32).to_le_bytes());
    raw_wire.extend_from_slice(raw_id);
    raw_wire.push(0x01 | 0x04 | 0x10); // Value | SourceTimestamp | SourcePicoseconds
    raw_wire.push(12); // Variant String
    raw_wire.extend_from_slice(&(raw_val.len() as i32).to_le_bytes());
    raw_wire.extend_from_slice(raw_val);
    raw_wire.extend_from_slice(&ft_src.to_le_bytes());
    raw_wire.extend_from_slice(&750u16.to_le_bytes()); // 750 * 10 ps = 7.5 ns -> +7 ns folded into t_dev
    let sz = (raw_wire.len() as u32).to_le_bytes();
    raw_wire[4..8].copy_from_slice(&sz);

    let decoded_raw = decode_opcua_telemetry_frame(&raw_wire).expect("decode raw hostile OPC UA frame");
    let mut log = TelemetryReplayLog::new(Uuid::from_bytes([0x55; 16]), Uuid::from_bytes([0x66; 16]));
    log.ingest_opcua_message(&decoded_raw, "opc.tcp://raw", ts_src + 1_000, TimeSource::Ptp)
        .expect("ingest raw hostile OPC UA frame");
    assert_eq!(log.entries()[0].record.timestamp.t_dev, Some(ts_src + 7));
    let json = std::str::from_utf8(&log.entries()[0].canonical_record_json).expect("utf8");
    assert!(!json.contains('\u{202E}') && !json.contains('\x1b') && !json.contains('\x07'));
    assert!(json.contains("\\\\u{202e}") && !json.contains("\\\\\\\\u{202e}"));
    log.verify_chain().expect("verify_chain after raw hostile ingest");

    // Multi-DeviceStream with shared dataItemId="x_pos" + BAR float overflow + exact -459.67 F (N6).
    let multi_dev = br#"<MTConnectStreams>
      <Header creationTime="2026-12-25T00:00:00Z" sender="s" instanceId="1" version="2.2" nextSequence="10" firstSequence="1" lastSequence="9"/>
      <Streams>
        <DeviceStream name="CMM_A" uuid="dev-a">
          <ComponentStream component="Linear" componentId="x"><Samples>
            <Position dataItemId="x_pos" timestamp="2026-12-25T00:00:00Z" sequence="5" units="MILLIMETER">10.0</Position>
          </Samples></ComponentStream>
        </DeviceStream>
        <DeviceStream name="CMM_B" uuid="dev-b">
          <ComponentStream component="Linear" componentId="x"><Samples>
            <Position dataItemId="x_pos" timestamp="2026-12-25T00:00:00Z" sequence="5" units="MILLIMETER">20.0</Position>
          </Samples></ComponentStream>
        </DeviceStream>
      </Streams>
    </MTConnectStreams>"#;
    let multi = decode_mtconnect_streams(multi_dev, None, None).expect("multi-DeviceStream");
    assert_eq!(multi.observations.len(), 2);

    assert_eq!(fid_hal_telemetry::normalize_mtconnect_unit(1e305, "BAR").unwrap_err().code(), "invalid_number");
    assert_eq!(
        fid_hal_telemetry::normalize_mtconnect_unit(-459.67, "FAHRENHEIT").expect("exact 0 K in Fahrenheit"),
        SampleValue::Si(Quantity::new(0.0, SiUnit::Kelvin).unwrap())
    );

    // Leading '+' rejected in OPC UA PubSub JSON NodeId & sequence (N5).
    let plus_node = br#"{"schema":"fid.opcua-telemetry/1","publisher_id":"p","sequence":1,"timestamp":"2026-12-25T01:00:00Z","items":[{"node_id":"ns=+2;i=5","status_code":0,"value":1.0}]}"#;
    assert_eq!(decode_opcua_pubsub_json(plus_node).unwrap_err().code(), "protocol_violation");
    let plus_seq = br#"{"schema":"fid.opcua-telemetry/1","publisher_id":"p","sequence":"+1","timestamp":"2026-12-25T01:00:00Z","items":[]}"#;
    assert_eq!(decode_opcua_pubsub_json(plus_seq).unwrap_err().code(), "protocol_violation");
}
