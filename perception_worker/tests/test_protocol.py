"""Unit tests for the dependency-free JSONL protocol layer."""

from __future__ import annotations

import json

import pytest

from perception_worker import protocol as p


# ---------------------------------------------------------------------------
# JSON helpers
# ---------------------------------------------------------------------------


def test_dumps_is_compact_ascii_json():
    text = p.dumps({"a": 1, "b": [1, 2]})
    assert text == '{"a":1,"b":[1,2]}'
    assert "\n" not in text


def test_dumps_rejects_nan():
    with pytest.raises(ValueError):
        p.dumps({"x": float("nan")})


def test_parse_message_accepts_object():
    assert p.parse_message('{"type":"request"}') == {"type": "request"}


@pytest.mark.parametrize(
    "line",
    ["", "not json", "{", "[1,2,3]", '"string"', "42", "null"],
)
def test_parse_message_rejects_non_objects(line):
    with pytest.raises(p.WorkerError) as info:
        p.parse_message(line)
    assert info.value.code in (p.E_BAD_JSON, p.E_BAD_MESSAGE)
    assert info.value.status == "error"


# ---------------------------------------------------------------------------
# protocol version
# ---------------------------------------------------------------------------


def test_check_protocol_lenient_when_missing():
    p.check_protocol({})


def test_check_protocol_requires_when_asked():
    with pytest.raises(p.WorkerError) as info:
        p.check_protocol({}, require=True)
    assert info.value.code == p.E_PROTOCOL_VERSION


@pytest.mark.parametrize("value", [2, 0, "1", True, None, 1.0])
def test_check_protocol_rejects_wrong_version(value):
    with pytest.raises(p.WorkerError) as info:
        p.check_protocol({"protocol": value})
    assert info.value.code == p.E_PROTOCOL_VERSION


def test_check_protocol_accepts_one():
    p.check_protocol({"protocol": 1})


# ---------------------------------------------------------------------------
# envelopes
# ---------------------------------------------------------------------------


def test_response_envelope_shape():
    message = p.response(
        "req-1",
        p.TASK_FACE_LANDMARKER,
        "ok",
        12.3456,
        model=p.model_info("m", "v", "sha"),
        coordinate_space=p.COORDINATE_SPACE,
        image_size=[100, 200],
        results={"faces": []},
    )
    assert message["protocol"] == 1
    assert message["type"] == "response"
    assert message["request_id"] == "req-1"
    assert message["task"] == p.TASK_FACE_LANDMARKER
    assert message["status"] == "ok"
    assert message["elapsed_ms"] == 12.346
    assert message["model"] == {"id": "m", "version": "v", "sha256": "sha"}
    assert message["coordinate_space"] == "image_pixels_normalized"
    assert message["image_size"] == [100, 200]
    assert message["results"] == {"faces": []}
    assert "error" not in message
    # must survive a round-trip through the wire format
    assert json.loads(p.dumps(message)) == message


def test_response_error_included_only_when_requested():
    message = p.response(None, None, "error", 0.0, error={"code": "E_X", "message": "bad"})
    assert message["error"] == {"code": "E_X", "message": "bad"}
    assert message["request_id"] is None
    assert message["results"] is None


def test_ready_message():
    ready = p.ready_message(123, "1.2.3", {"face_landmarker": {"id": "f"}}, 456.789)
    assert ready == {
        "protocol": 1,
        "type": "ready",
        "worker_pid": 123,
        "mediapipe_version": "1.2.3",
        "models": {"face_landmarker": {"id": "f"}},
        "cold_start_ms": 456.79,
    }


def test_startup_error_message():
    message = p.startup_error_message("E_MODEL_LOAD_FAILED", "boom")
    assert message["type"] == "error"
    assert message["error"] == {"code": "E_MODEL_LOAD_FAILED", "message": "boom"}


def test_bye_message():
    assert p.bye_message() == {"protocol": 1, "type": "bye", "status": "ok"}


# ---------------------------------------------------------------------------
# worker errors
# ---------------------------------------------------------------------------


def test_worker_error_defaults_to_error_status():
    error = p.WorkerError("E_BAD_REQUEST", "nope")
    assert error.status == "error"
    assert error.to_dict() == {"code": "E_BAD_REQUEST", "message": "nope"}
    assert str(error) == "nope"


def test_worker_error_unsupported_status():
    error = p.WorkerError(p.E_UNSUPPORTED_PIXEL_FORMAT, "nope", status="unsupported")
    assert error.status == "unsupported"


# ---------------------------------------------------------------------------
# options
# ---------------------------------------------------------------------------


def test_face_options_defaults():
    options = p.parse_face_options(None)
    assert isinstance(options, p.FaceOptions)
    assert options.num_faces == 4
    assert options.min_face_detection_confidence == 0.5
    assert options.min_face_presence_confidence == 0.5
    assert options.output_blendshapes is True
    assert options.output_transformation_matrix is True
    assert options.describe()["num_faces"] == 4
    assert len(options.cache_key) == 5


def test_face_options_custom():
    options = p.parse_face_options(
        {
            "num_faces": 2,
            "min_face_detection_confidence": 0.3,
            "min_face_presence_confidence": 0.4,
            "output_blendshapes": False,
            "output_transformation_matrix": False,
            "ignored_future_option": True,
        }
    )
    assert options.cache_key == (2, 0.3, 0.4, False, False)


def test_pose_options_defaults():
    options = p.parse_pose_options({})
    assert options.num_poses == 1
    assert options.output_segmentation_mask is True
    assert len(options.cache_key) == 4


def test_options_must_be_object():
    with pytest.raises(p.WorkerError) as info:
        p.parse_face_options([1, 2])
    assert info.value.code == p.E_BAD_OPTIONS


@pytest.mark.parametrize(
    "options",
    [
        {"num_faces": 0},
        {"num_faces": 17},
        {"num_faces": True},
        {"num_faces": "4"},
        {"min_face_detection_confidence": -0.1},
        {"min_face_detection_confidence": 1.1},
        {"min_face_detection_confidence": "0.5"},
        {"output_blendshapes": 1},
        {"output_transformation_matrix": "yes"},
    ],
)
def test_face_options_reject_invalid(options):
    with pytest.raises(p.WorkerError) as info:
        p.parse_face_options(options)
    assert info.value.code == p.E_BAD_OPTIONS


@pytest.mark.parametrize(
    "options",
    [
        {"num_poses": 0},
        {"num_poses": 9},
        {"num_poses": False},
        {"min_pose_detection_confidence": 2},
        {"min_pose_presence_confidence": -1},
        {"output_segmentation_mask": 0},
    ],
)
def test_pose_options_reject_invalid(options):
    with pytest.raises(p.WorkerError) as info:
        p.parse_pose_options(options)
    assert info.value.code == p.E_BAD_OPTIONS
