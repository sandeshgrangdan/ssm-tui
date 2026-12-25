#!/usr/bin/env python3
"""Tests of the stand-in for AWS, demo/mock_aws.py.

Run them from any folder:

    python3 demo/test_mock.py

Every test starts the stand-in as its own program, on a free port, and talks
to it with plain HTTP, the way the AWS SDK does. So every test begins with the
same made-up data, and no test can disturb another.

The last tests are about demo/try.sh. They run it in a pretend repository with
a pretend ssm-tui, so they start no real ssm-tui and need no build.
"""

import base64
import contextlib
import http.client
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import xml.etree.ElementTree as ElementTree
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "mock_aws.py"
JSON_TYPE = "application/x-amz-json-1.1"
FORM = {"Content-Type": "application/x-www-form-urlencoded"}
WHO_AM_I = "Action=GetCallerIdentity&Version=2011-06-15"
ACCOUNT = "123456789012"
# The stand-in plays a second account for a request that is signed with an
# access key id that starts with `second`.
SECOND_ACCOUNT = "210987654321"
SECOND_KEY = "second-testing"
CALLER = f"arn:aws:sts::{ACCOUNT}:assumed-role/DemoAdmin/demo.user"
MAYA = (
    f"arn:aws:sts::{ACCOUNT}:assumed-role/AWSReservedSSO_Developer_abcdef0123456789/"
    "maya.rivera@example.com"
)
BOT = f"arn:aws:iam::{ACCOUNT}:user/deploy-bot"
ENVIRONMENTS = ("dev", "qa", "uat", "prod")
# The product whose environments are separate accounts: the same names in both.
LEDGER = ("/ledger/api-token", "/ledger/env", "/ledger/feature-flags")
# The order in which DescribeParameters lists them: by name.
BY_NAME = sorted(ENVIRONMENTS)
DAY = 86400
# How a real credential starts. Each is written in two parts, so that a tool that
# searches the repository for leaked secrets does not stop at this file.
LOOKS_REAL = ("AK" "IA", "AS" "IA", "sk" "_live", "gh" "p_", "xo" "x", "-----" "BEGIN")


class Running:
    """A stand-in that runs as its own program, the way a user starts it."""

    def __init__(self, *options):
        self.process = subprocess.Popen(
            [sys.executable, str(SCRIPT), "--port", "0", *options],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        # The first line on standard error names the port that it took.
        banner = self.process.stderr.readline()
        found = re.search(r"http://127\.0\.0\.1:(\d+)", banner)
        if not found:
            self.process.kill()
            said = banner + self.process.stderr.read()
            self.process.wait()
            self.process.stdout.close()
            self.process.stderr.close()
            raise RuntimeError(f"The stand-in did not start. It said:\n{said}")
        self.port = int(found.group(1))
        # What it prints: one line for each request, and its complaints.
        self.printed, self.complaints = [], []
        self.readers = [
            threading.Thread(target=self.collect, args=(stream, lines), daemon=True)
            for stream, lines in (
                (self.process.stdout, self.printed),
                (self.process.stderr, self.complaints),
            )
        ]
        for reader in self.readers:
            reader.start()

    @staticmethod
    def collect(stream, lines):
        for line in stream:
            lines.append(line.rstrip("\n"))

    def post(self, body, target=None, path="/", headers=None):
        """Sends one request. Returns the HTTP status, the headers and the text of the answer."""
        sent = {"Content-Type": JSON_TYPE}
        if target:
            sent["X-Amz-Target"] = target
        sent.update(headers or {})
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=20)
        try:
            connection.request("POST", path, body=body.encode("utf-8"), headers=sent)
            response = connection.getresponse()
            return response.status, response.headers, response.read().decode("utf-8")
        finally:
            connection.close()

    def stop(self):
        """Stops the stand-in. Returns the lines that it printed on standard output."""
        if self.process.poll() is None:
            self.process.terminate()
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        for reader in self.readers:
            reader.join(timeout=10)
        self.process.stdout.close()
        self.process.stderr.close()
        return list(self.printed)


def signed_by(access_key, region="us-east-1", service="ssm"):
    """The header that the AWS SDK signs a request with.

    The stand-in reads the access key id and the Region from it, and nothing else,
    so the signature is not a real one.
    """
    return {
        "Authorization": f"AWS4-HMAC-SHA256 Credential={access_key}/20260101/{region}/{service}/"
        "aws4_request, SignedHeaders=host;x-amz-date, Signature=0000"
    }


def message_of(answer):
    """The text of an error. AWS spells its key `message` or `Message`."""
    return answer.get("message") or answer.get("Message") or ""


def lines_of(value):
    """The lines of a .env file as a dictionary."""
    return dict(line.split("=", 1) for line in value.splitlines())


def version_with(stages, label):
    """The id of the version that carries a staging label."""
    (found,) = [version for version, labels in stages.items() if label in labels]
    return found


def local_name(element):
    """The name of an XML element without its namespace."""
    return element.tag.rpartition("}")[2]


class StandInTest(unittest.TestCase):
    """Starts a fresh stand-in for every test."""

    # What the stand-in is started with, besides the port.
    options = ()
    maxDiff = None

    def setUp(self):
        self.stand_in = Running(*self.options)
        self.addCleanup(self.stand_in.stop)
        # The access key id that the requests are signed with. None: not signed.
        self.access_key = None

    def tearDown(self):
        self.stand_in.stop()
        # A traceback here means that the stand-in itself went wrong.
        self.assertEqual(self.stand_in.complaints, [], "The stand-in wrote to standard error.")

    # --- Requests ---

    def post(self, body, target=None, path="/", headers=None):
        if self.access_key:
            headers = dict(signed_by(self.access_key), **(headers or {}))
        return self.stand_in.post(body, target, path, headers)

    @contextlib.contextmanager
    def second_account(self):
        """Inside this block every request is signed for the second account."""
        before, self.access_key = self.access_key, SECOND_KEY
        try:
            yield
        finally:
            self.access_key = before

    def call(self, target, **body):
        status, _, text = self.post(json.dumps(body), target)
        return status, json.loads(text)

    def answered(self, target, **body):
        status, answer = self.call(target, **body)
        self.assertEqual(status, 200, answer)
        return answer

    def refused(self, code, target, **body):
        """Checks that a call is refused with this error code. Returns the message."""
        status, answer = self.call(target, **body)
        self.assertEqual((status, answer.get("__type")), (400, code), answer)
        return message_of(answer)

    def ssm(self, operation, **body):
        return self.answered(f"AmazonSSM.{operation}", **body)

    def ssm_refuses(self, code, operation, **body):
        return self.refused(code, f"AmazonSSM.{operation}", **body)

    def sm(self, operation, **body):
        return self.answered(f"secretsmanager.{operation}", **body)

    def sm_refuses(self, code, operation, **body):
        return self.refused(code, f"secretsmanager.{operation}", **body)

    def control(self, **request):
        status, _, text = self.post(json.dumps(request), path="/__control")
        answer = json.loads(text)
        self.assertEqual((status, answer.get("ok")), (200, True), answer)
        return answer

    def control_refuses(self, **request):
        """Checks that the control address refuses a request. Returns why."""
        status, _, text = self.post(json.dumps(request), path="/__control")
        answer = json.loads(text)
        self.assertEqual((status, answer.get("ok")), (400, False), answer)
        return answer["error"]

    def who_am_i(self):
        """Asks STS who the caller is. Returns the HTTP status and the XML."""
        status, headers, xml = self.post(WHO_AM_I, headers=FORM)
        self.assertEqual(headers["Content-Type"], "text/xml")
        return status, ElementTree.fromstring(xml)

    # --- What is stored ---

    def state(self, **which):
        return self.control(action="state", **which)

    def described(self, **body):
        """Every parameter that DescribeParameters lists, from all its pages."""
        found, token = [], None
        while True:
            if token:
                body["NextToken"] = token
            answer = self.ssm("DescribeParameters", **body)
            found += answer["Parameters"]
            token = answer.get("NextToken")
            if not token:
                return found

    def names(self, *filters):
        return [found["Name"] for found in self.described(ParameterFilters=list(filters))]

    def metadata(self, name):
        (found,) = self.described(ParameterFilters=[{"Key": "Name", "Values": [name]}])
        return found

    def value(self, name):
        return self.ssm("GetParameter", Name=name, WithDecryption=True)["Parameter"]["Value"]

    def history(self, name):
        """Every version of a parameter, oldest first, with the values readable."""
        found, token = [], None
        while True:
            body = {"Name": name, "WithDecryption": True}
            if token:
                body["NextToken"] = token
            answer = self.ssm("GetParameterHistory", **body)
            found += answer["Parameters"]
            token = answer.get("NextToken")
            if not token:
                return found

    def listed_secrets(self, **body):
        """Every secret that ListSecrets gives, from all its pages."""
        found, token = [], None
        while True:
            if token:
                body["NextToken"] = token
            answer = self.sm("ListSecrets", **body)
            found += answer["SecretList"]
            token = answer.get("NextToken")
            if not token:
                return found

    def secret_names(self, **body):
        return sorted(secret["Name"] for secret in self.listed_secrets(**body))

    def stages(self, name):
        """Version id -> staging labels, as DescribeSecret gives them."""
        return self.sm("DescribeSecret", SecretId=name)["VersionIdsToStages"]

    def version_count(self, name):
        answer = self.sm("ListSecretVersionIds", SecretId=name, IncludeDeprecated=True)
        return len(answer["Versions"])


class PutParameterTest(StandInTest):
    """The rules of PutParameter. They decide what a save in ssm-tui does."""

    def test_a_new_parameter_needs_a_type(self):
        message = self.ssm_refuses("ValidationException", "PutParameter", Name="/dev/shop/new", Value="1")
        self.assertIn("type is required", message)
        answer = self.ssm("PutParameter", Name="/dev/shop/new", Value="1", Type="String")
        self.assertEqual(answer, {"Version": 1, "Tier": "Standard"})
        created = self.metadata("/dev/shop/new")
        self.assertEqual((created["Type"], created["DataType"]), ("String", "text"))
        self.ssm_refuses("ValidationException", "PutParameter", Name="/dev/shop/other", Value="1", Type="Text")

    def test_an_existing_name_needs_overwrite(self):
        for overwrite in ({}, {"Overwrite": False}):
            message = self.ssm_refuses(
                "ParameterAlreadyExists",
                "PutParameter",
                Name="/dev/shop/env",
                Value="X=1",
                Type="String",
                **overwrite,
            )
            self.assertIn("overwrite", message)
        self.assertEqual(self.metadata("/dev/shop/env")["Version"], 6)
        self.assertNotEqual(self.value("/dev/shop/env"), "X=1")

    def test_overwrite_writes_the_next_version_with_who_and_when(self):
        # A moment after the start, so that the two times can be told apart.
        time.sleep(0.05)
        before = time.time()
        answer = self.ssm("PutParameter", Name="/dev/shop/env", Value="X=1", Overwrite=True)
        after = time.time()
        self.assertEqual(answer, {"Version": 7, "Tier": "Standard"})
        latest = self.metadata("/dev/shop/env")
        self.assertEqual((latest["Version"], latest["LastModifiedUser"]), (7, CALLER))
        # The time of the write, and not the time of the start.
        self.assertTrue(before - 0.002 <= latest["LastModifiedDate"] <= after + 0.002, latest)
        self.assertEqual(self.value("/dev/shop/env"), "X=1")
        history = self.history("/dev/shop/env")
        self.assertEqual([entry["Version"] for entry in history], [1, 2, 3, 4, 5, 6, 7])
        # The versions from before keep their value and their writer.
        self.assertIn("DB_HOST=db.dev.example.com", history[5]["Value"])
        self.assertEqual(history[5]["LastModifiedUser"], MAYA)

    def test_overwrite_creates_a_parameter_that_is_not_there(self):
        answer = self.ssm("PutParameter", Name="/dev/shop/new", Value="1", Type="String", Overwrite=True)
        self.assertEqual(answer["Version"], 1)

    def test_overwrite_keeps_the_type_unless_one_is_sent(self):
        name = "/dev/shop/allowed-origins"
        self.assertEqual(self.metadata(name)["Type"], "StringList")
        both = "https://a.example.com,https://b.example.com"
        self.ssm("PutParameter", Name=name, Value=both, Overwrite=True)
        self.assertEqual(self.metadata(name)["Type"], "StringList")
        self.ssm("PutParameter", Name=name, Value="https://a.example.com", Type="String", Overwrite=True)
        self.assertEqual(self.metadata(name)["Type"], "String")

    def test_overwrite_keeps_the_description_unless_one_is_sent(self):
        name = "/qa/shop/env"
        old = self.metadata(name)["Description"]
        self.assertTrue(old)
        self.ssm("PutParameter", Name=name, Value="X=1", Overwrite=True)
        self.assertEqual(self.metadata(name)["Description"], old)
        self.ssm("PutParameter", Name=name, Value="X=2", Overwrite=True, Description="A new description")
        self.assertEqual(self.metadata(name)["Description"], "A new description")
        descriptions = [entry["Description"] for entry in self.history(name)]
        self.assertEqual(descriptions[-3:], [old, old, "A new description"])

    def test_overwrite_keeps_the_data_type_unless_one_is_sent(self):
        name = "/dev/billing/max-retries"
        message = self.ssm_refuses("ValidationException", "PutParameter", Name=name, Value="many", Overwrite=True)
        self.assertIn("not a valid integer", message)
        self.ssm("PutParameter", Name=name, Value="4", Overwrite=True)
        self.assertEqual(self.metadata(name)["DataType"], "integer")
        self.ssm("PutParameter", Name=name, Value="many", Overwrite=True, DataType="text")
        self.assertEqual(self.metadata(name)["DataType"], "text")

    def test_url_json_and_jsonc_need_an_advanced_parameter(self):
        values = {
            "url": "https://shop.example.com/health",
            "json": '{"a": 1}',
            "jsonc": '{"a": 1} // why',
        }
        for data_type, value in values.items():
            with self.subTest(data_type=data_type):
                name = f"/dev/shop/a-{data_type}"
                write = {"Name": name, "Value": value, "Type": "String", "DataType": data_type}
                for tier in ({}, {"Tier": "Standard"}):
                    message = self.ssm_refuses("ValidationException", "PutParameter", **write, **tier)
                    self.assertIn("only supported for advanced parameters", message)
                answer = self.ssm("PutParameter", **write, Tier="Intelligent-Tiering")
                self.assertEqual(answer, {"Version": 1, "Tier": "Advanced"})
                stored = self.metadata(name)
                self.assertEqual((stored["Tier"], stored["DataType"]), ("Advanced", data_type))
                again = self.ssm("PutParameter", **write, Tier="Advanced", Overwrite=True)
                self.assertEqual(again, {"Version": 2, "Tier": "Advanced"})

    def test_intelligent_tiering_is_standard_until_something_needs_more(self):
        small = self.ssm(
            "PutParameter", Name="/t/small", Value="x", Type="String", Tier="Intelligent-Tiering"
        )
        self.assertEqual(small["Tier"], "Standard")
        large = self.ssm(
            "PutParameter", Name="/t/large", Value="x" * 4097, Type="String", Tier="Intelligent-Tiering"
        )
        self.assertEqual(large["Tier"], "Advanced")

    def test_the_tier_can_go_up_but_not_back(self):
        name = "/dev/shop/env"
        self.assertEqual(self.metadata(name)["Tier"], "Standard")
        up = self.ssm("PutParameter", Name=name, Value="X=1", Overwrite=True, Tier="Advanced")
        self.assertEqual(up["Tier"], "Advanced")
        message = self.ssm_refuses(
            "ValidationException", "PutParameter", Name=name, Value="X=2", Overwrite=True, Tier="Standard"
        )
        self.assertIn("downgrade", message)
        # A write that names no tier, or lets AWS choose, leaves it Advanced.
        for number, tier in enumerate(({}, {"Tier": "Intelligent-Tiering"})):
            kept = self.ssm("PutParameter", Name=name, Value=f"X={number}", Overwrite=True, **tier)
            self.assertEqual(kept["Tier"], "Advanced")
        self.assertEqual(self.metadata(name)["Tier"], "Advanced")
        self.ssm_refuses("ValidationException", "PutParameter", Name="/t/x", Value="1", Type="String", Tier="Big")

    def test_a_value_has_a_size_limit_in_bytes(self):
        def put(name, value, **more):
            return {"Name": name, "Value": value, "Type": "String", **more}

        self.ssm("PutParameter", **put("/t/standard", "x" * 4096))
        message = self.ssm_refuses("ValidationException", "PutParameter", **put("/t/standard-over", "x" * 4097))
        self.assertIn("4096", message)
        self.ssm("PutParameter", **put("/t/advanced", "x" * 8192, Tier="Advanced"))
        message = self.ssm_refuses(
            "ValidationException", "PutParameter", **put("/t/advanced-over", "x" * 8193, Tier="Advanced")
        )
        self.assertIn("8192", message)
        # Bytes count, not letters: this letter takes two bytes.
        self.ssm("PutParameter", **put("/t/bytes", "é" * 2048))
        self.ssm_refuses("ValidationException", "PutParameter", **put("/t/bytes-over", "é" * 2049))

    def test_a_value_must_fit_its_data_type(self):
        cases = {
            "integer": (
                ["0", "443", "-42", "2147483647", "-2147483648"],
                ["007", "+7", "7.0", " 7", "1e3", "seven", "2147483648", "-2147483649"],
            ),
            "boolean": (
                ["true", "True", "TRUE", "false", "False", "FALSE", "0", "1"],
                ["yes", "tRuE", "2", "on", " true"],
            ),
            "float": (
                ["3.14", "-0.5", "1e5", "42", "6.02E23"],
                ["NaN", "Infinity", "1e999", "1e-999", "1,5", "abc", "1.5f"],
            ),
            "json": (
                ['{"a": 1}', "[1, 2]", "{}", '{"a": {"b": [true, null]}}'],
                ["{", '"text"', "42", '{"a": 1, "a": 2}', "{'a': 1}", '{"a": 1,}', '{"a": NaN}'],
            ),
            "jsonc": (
                ['{"a": 1} // note', '/* why */ {"a": [1, 2]}', '{"url": "https://example.com/x"}'],
                ['{"a": 1,}', "// only a comment", '{"a": 1} /* open', "nope", '"text" // note'],
            ),
            "binary": (["0", "0101"], ["012", "0b01", ""]),
            "ipv4-address": (["192.0.2.1"], ["192.0.2.1/24", "192.0.2.01", "192.0.2", "2001:db8::1"]),
            "ipv6-address": (["2001:db8::1", "::1"], ["2001:db8::1/64", "[2001:db8::1]", "192.0.2.1"]),
            "aws:account:id": ([ACCOUNT], ["12345678901", "1234567890123", "12345678901a"]),
            "hostname": (["db.dev.example.com", "db"], ["db_1.example.com", "192.0.2.1", "-db.example.com"]),
            "email": (["ops@example.com"], ["ops", "ops@example", "ops @example.com", "<ops@example.com>"]),
            "url": (
                ["https://shop.example.com/a?b=1", "redis://cache.dev.example.com:6379/0"],
                ["shop.example.com", "https://", "https://user:demo@shop.example.com"],
            ),
        }
        number = 0
        for data_type, (good, bad) in cases.items():
            for value, fits in [(value, True) for value in good] + [(value, False) for value in bad]:
                number += 1
                with self.subTest(data_type=data_type, value=value):
                    write = {
                        "Name": f"/t/value-{number}",
                        "Value": value,
                        "Type": "String",
                        "DataType": data_type,
                        "Tier": "Intelligent-Tiering",
                    }
                    if fits:
                        self.ssm("PutParameter", **write)
                        self.assertEqual(self.value(write["Name"]), value)
                    else:
                        self.ssm_refuses("ValidationException", "PutParameter", **write)
                        self.ssm_refuses("ParameterNotFound", "GetParameter", Name=write["Name"])

    def test_the_message_names_what_is_wrong_with_a_value(self):
        def refused(data_type, value, kind="String"):
            return self.ssm_refuses(
                "ValidationException",
                "PutParameter",
                Name="/t/x",
                Value=value,
                Type=kind,
                DataType=data_type,
                Tier="Advanced",
            )

        self.assertIn("The parameter value is not a valid integer.", refused("integer", "007"))
        self.assertIn("outside the supported integer range", refused("integer", "5000000000"))
        self.assertIn("The parameter value is not a valid boolean.", refused("boolean", "yes"))
        self.assertIn("The parameter value is not a valid float.", refused("float", "NaN"))
        self.assertIn("The parameter value is not valid JSON.", refused("json", "{"))
        self.assertIn("JSON object or array", refused("json", "42"))
        self.assertIn("duplicate object key", refused("json", '{"a": 1, "a": 2}'))
        self.assertIn("The parameter value is not valid JSONC.", refused("jsonc", '{"a": 1,}'))

    def test_every_item_of_a_list_is_checked(self):
        write = {"Name": "/dev/shop/alerts", "Type": "StringList", "DataType": "email"}
        message = self.ssm_refuses(
            "ValidationException", "PutParameter", Value="ops@example.com,nobody", **write
        )
        self.assertIn("Element 2 of the StringList", message)
        self.ssm("PutParameter", Value="ops@example.com,dev@example.com", **write)

    def test_which_types_go_with_which_data_type(self):
        any_type = {"String", "StringList", "SecureString"}
        one_value = {"String", "SecureString"}
        allowed = {
            "text": (any_type, "x"),
            "aws:ec2:image": ({"String"}, "ami-0123456789abcdef0"),
            "aws:region": (one_value, "eu-west-1"),
            "aws:account:id": (any_type, ACCOUNT),
            "email": (any_type, "ops@example.com"),
            "ipv4-address": (any_type, "192.0.2.1"),
            "ipv6-address": (any_type, "2001:db8::1"),
            "boolean": (one_value, "true"),
            "integer": (one_value, "42"),
            "float": (one_value, "1.5"),
            "binary": (one_value, "0101"),
            "hostname": (one_value, "db.dev.example.com"),
            "url": (one_value, "https://shop.example.com"),
            "json": (one_value, '{"a": 1}'),
            "jsonc": (one_value, '{"a": 1} // note'),
        }
        number = 0
        for data_type, (types, value) in allowed.items():
            for kind in ("String", "StringList", "SecureString"):
                number += 1
                with self.subTest(data_type=data_type, type=kind):
                    write = {
                        "Name": f"/t/combination-{number}",
                        "Value": value,
                        "Type": kind,
                        "DataType": data_type,
                        "Tier": "Intelligent-Tiering",
                    }
                    if kind in types:
                        self.ssm("PutParameter", **write)
                        stored = self.metadata(write["Name"])
                        self.assertEqual((stored["Type"], stored["DataType"]), (kind, data_type))
                    else:
                        message = self.ssm_refuses("ValidationException", "PutParameter", **write)
                        self.assertIn(
                            f"The {data_type} data type is not supported for the following input "
                            f"type: {kind}",
                            message,
                        )

    def test_an_unknown_data_type_is_refused(self):
        message = self.ssm_refuses(
            "ValidationException", "PutParameter", Name="/t/x", Value="1", Type="String", DataType="int"
        )
        self.assertIn("The following data type is not supported: int", message)

    def test_an_image_id_can_not_become_another_data_type(self):
        image = "ami-0123456789abcdef0"
        self.ssm("PutParameter", Name="/t/image", Value=image, Type="String", DataType="aws:ec2:image")
        self.ssm_refuses(
            "ValidationException", "PutParameter", Name="/t/image", Value="x", Overwrite=True, DataType="text"
        )
        self.ssm_refuses(
            "ValidationException",
            "PutParameter",
            Name="/dev/shop/env",
            Value=image,
            Overwrite=True,
            DataType="aws:ec2:image",
        )

    def test_only_a_secure_string_takes_a_key(self):
        for kind in ("String", "StringList"):
            message = self.ssm_refuses(
                "ValidationException", "PutParameter", Name="/t/x", Value="1", Type=kind, KeyId="alias/shop-key"
            )
            self.assertIn("KeyId is required for SecureString type parameter only", message)
        self.ssm("PutParameter", Name="/t/x", Value="1", Type="SecureString", KeyId="alias/shop-key")
        self.assertEqual(self.metadata("/t/x")["KeyId"], "alias/shop-key")

    def test_a_secure_string_without_a_key_gets_the_default_key(self):
        self.ssm("PutParameter", Name="/t/token", Value="demo-only-token", Type="SecureString")
        self.assertEqual(self.metadata("/t/token")["KeyId"], "alias/aws/ssm")

    def test_an_overwrite_without_a_key_does_not_keep_the_key(self):
        """The trap for a save: the type stays, the key does not."""
        name = "/dev/shop/api-token"
        self.assertEqual(self.metadata(name)["KeyId"], "alias/shop-key")
        self.ssm("PutParameter", Name=name, Value="demo-only-token-new", Overwrite=True)
        latest = self.metadata(name)
        self.assertEqual((latest["Type"], latest["KeyId"]), ("SecureString", "alias/aws/ssm"))
        self.ssm("PutParameter", Name=name, Value="demo-only-token-newer", Overwrite=True, KeyId="alias/shop-key")
        self.assertEqual(self.metadata(name)["KeyId"], "alias/shop-key")
        keys = [entry["KeyId"] for entry in self.history(name)]
        self.assertEqual(
            keys, ["alias/aws/ssm", "alias/shop-key", "alias/shop-key", "alias/aws/ssm", "alias/shop-key"]
        )

    def test_names_that_are_refused(self):
        for name in ("dev/shop/x", "/dev/shop/a b", "/dev//x", "/dev/shop/", "/", "a,b", "ssm-x", "/ssm/x", ""):
            with self.subTest(name=name):
                self.ssm_refuses("ValidationException", "PutParameter", Name=name, Value="1", Type="String")
        self.ssm("PutParameter", Name="plain_name.1-a", Value="1", Type="String")
        fifteen = "/" + "/".join("abcdefghijklmno")
        self.ssm("PutParameter", Name=fifteen, Value="1", Type="String")
        self.ssm_refuses(
            "HierarchyLevelLimitExceededException", "PutParameter", Name=fifteen + "/p", Value="1", Type="String"
        )

    def test_an_empty_value_is_refused(self):
        self.ssm_refuses("ValidationException", "PutParameter", Name="/t/x", Value="", Type="String")
        self.ssm_refuses("ValidationException", "PutParameter", Name="/t/x", Type="String")

    def test_tags_can_not_come_with_an_overwrite(self):
        tags = [{"Key": "team", "Value": "shop"}]
        self.ssm("PutParameter", Name="/t/tagged", Value="1", Type="String", Tags=tags)
        message = self.ssm_refuses(
            "ValidationException", "PutParameter", Name="/t/tagged", Value="2", Overwrite=True, Tags=tags
        )
        self.assertIn("tags and overwrite can't be used together", message)

    def test_what_the_stand_in_does_not_support_is_refused(self):
        """Better a clear refusal than an answer that AWS would not give."""
        write = {"Name": "/t/x", "Value": "1", "Type": "String"}
        for more in ({"AllowedPattern": "^[0-9]+$"}, {"Policies": "[{}]"}):
            message = self.ssm_refuses("ValidationException", "PutParameter", **write, **more)
            self.assertIn("The stand-in does not support", message)
        message = self.ssm_refuses(
            "ValidationException", "PutParameter", **dict(write, Type="SecureString", DataType="aws:ssm:integration")
        )
        self.assertIn("The stand-in does not support", message)


class ReadParametersTest(StandInTest):
    """Listing, reading and deleting parameters."""

    def test_describe_parameters_gives_pages(self):
        names, sizes, token = [], [], None
        while True:
            body = {"MaxResults": 10}
            if token:
                body["NextToken"] = token
            answer = self.ssm("DescribeParameters", **body)
            sizes.append(len(answer["Parameters"]))
            names += [found["Name"] for found in answer["Parameters"]]
            token = answer.get("NextToken")
            if not token:
                break
        self.assertEqual(sizes, [10, 10, 9])
        self.assertEqual(names, sorted(set(names)))
        # Ten is the page size when the request names none.
        self.assertEqual(len(self.ssm("DescribeParameters")["Parameters"]), 10)
        whole = self.ssm("DescribeParameters", MaxResults=50)
        self.assertEqual(len(whole["Parameters"]), 29)
        self.assertNotIn("NextToken", whole)

    def test_describe_parameters_refuses_a_bad_page_size_or_token(self):
        for size in (0, 51, "10"):
            self.ssm_refuses("ValidationException", "DescribeParameters", MaxResults=size)
        self.ssm_refuses("InvalidNextToken", "DescribeParameters", NextToken="not a token")

    def test_describe_parameters_gives_the_details_but_no_value(self):
        token = self.metadata("/dev/shop/api-token")
        self.assertEqual(
            set(token),
            {
                "Name",
                "ARN",
                "Type",
                "KeyId",
                "LastModifiedDate",
                "LastModifiedUser",
                "Description",
                "Version",
                "Tier",
                "DataType",
                "Policies",
            },
        )
        self.assertEqual(token["ARN"], f"arn:aws:ssm:us-east-1:{ACCOUNT}:parameter/dev/shop/api-token")
        self.assertEqual(
            (token["Type"], token["KeyId"], token["Version"], token["Tier"], token["DataType"]),
            ("SecureString", "alias/shop-key", 3, "Standard", "text"),
        )
        self.assertEqual(token["Description"], "Token for the shop API (dev)")
        self.assertEqual(token["LastModifiedUser"], BOT)
        self.assertEqual(token["Policies"], [])
        # A date is a number of seconds, and a version is a whole number.
        self.assertIsInstance(token["LastModifiedDate"], (int, float))
        self.assertIsInstance(token["Version"], int)
        self.assertNotIn("KeyId", self.metadata("/dev/shop/env"))

    def test_name_filter(self):
        one = ["/dev/shop/env"]
        self.assertEqual(self.names({"Key": "Name", "Option": "Equals", "Values": one}), one)
        # Equals is the option when a filter names none.
        self.assertEqual(self.names({"Key": "Name", "Values": one}), one)
        self.assertEqual(self.names({"Key": "Name", "Values": ["/nope"]}), [])
        begins = self.names({"Key": "Name", "Option": "BeginsWith", "Values": ["/dev/shop/"]})
        self.assertEqual(
            begins,
            [
                "/dev/shop/allowed-origins",
                "/dev/shop/api-token",
                "/dev/shop/env",
                "/dev/shop/feature-flags",
                "/dev/shop/maintenance-mode",
            ],
        )
        contains = self.names({"Key": "Name", "Option": "Contains", "Values": ["billing/env"]})
        self.assertEqual(contains, [f"/{env}/billing/env" for env in BY_NAME])
        # BeginsWith looks at the start of the name only.
        self.assertEqual(self.names({"Key": "Name", "Option": "BeginsWith", "Values": ["/shop/"]}), [])
        # One matching value is enough.
        either = self.names({"Key": "Name", "Values": ["/qa/shop/env", "/nope", "/dev/shop/env"]})
        self.assertEqual(either, ["/dev/shop/env", "/qa/shop/env"])

    def test_a_filtered_page_can_be_empty_and_still_name_a_next_page(self):
        """As with AWS. A client has to read on until no token comes back."""
        wanted = {"Key": "Name", "Values": ["/uat/shop/env"]}
        first = self.ssm("DescribeParameters", ParameterFilters=[wanted])
        self.assertEqual(first["Parameters"], [])
        self.assertIn("NextToken", first)
        self.assertEqual(self.names(wanted), ["/uat/shop/env"])

    def test_other_filters(self):
        tokens = [f"/{env}/shop/api-token" for env in BY_NAME]
        flags = [f"/{env}/shop/feature-flags" for env in BY_NAME]
        secure = sorted(tokens + ["/ledger/api-token"])
        as_json = sorted(flags + ["/ledger/feature-flags"])
        self.assertEqual(self.names({"Key": "Type", "Values": ["SecureString"]}), secure)
        self.assertEqual(self.names({"Key": "KeyId", "Values": ["alias/shop-key"]}), tokens)
        self.assertEqual(self.names({"Key": "DataType", "Values": ["json", "jsonc"]}), as_json)
        self.assertEqual(self.names({"Key": "Tier", "Values": ["Advanced"]}), as_json)
        below = self.names({"Key": "Path", "Option": "Recursive", "Values": ["/dev"]})
        self.assertEqual(len(below), 7)
        self.assertTrue(all(name.startswith("/dev/") for name in below))
        # OneLevel is the option of Path when a filter names none.
        self.assertEqual(self.names({"Key": "Path", "Values": ["/dev"]}), [])
        self.assertEqual(
            self.names({"Key": "Path", "Values": ["/dev/billing"]}),
            ["/dev/billing/env", "/dev/billing/max-retries"],
        )
        # A parameter must pass every filter.
        both = self.names(
            {"Key": "Type", "Values": ["SecureString"]},
            {"Key": "Path", "Option": "Recursive", "Values": ["/prod"]},
        )
        self.assertEqual(both, ["/prod/shop/api-token"])

    def test_filters_that_are_refused(self):
        by_name = {"Key": "Name", "Values": ["/dev/shop/env"]}
        refused = (
            ("InvalidFilterKey", [by_name, by_name]),
            ("InvalidFilterOption", [{"Key": "Name", "Option": "EndsWith", "Values": ["env"]}]),
            ("InvalidFilterValue", [{"Key": "DataType", "Values": ["nothing"]}]),
            ("InvalidFilterValue", [{"Key": "Name", "Values": []}]),
            ("ValidationException", [{"Key": "Colour", "Values": ["red"]}]),
            ("ValidationException", [{"Key": "tag:team", "Values": ["shop"]}]),
            ("ValidationException", [{"Key": "Label", "Values": ["live"]}]),
        )
        for code, filters in refused:
            with self.subTest(filters=filters):
                self.ssm_refuses(code, "DescribeParameters", ParameterFilters=filters)
        message = self.ssm_refuses("ValidationException", "DescribeParameters", Filters=[by_name])
        self.assertIn("ParameterFilters", message)

    def test_get_parameters(self):
        asked = ["/dev/shop/env", "/nope", "/dev/shop/api-token"]
        answer = self.ssm("GetParameters", Names=asked, WithDecryption=True)
        self.assertEqual(answer["InvalidParameters"], ["/nope"])
        env, token = answer["Parameters"]
        self.assertEqual((env["Name"], token["Name"]), ("/dev/shop/env", "/dev/shop/api-token"))
        self.assertEqual(
            set(env), {"Name", "Type", "Value", "Version", "LastModifiedDate", "ARN", "DataType"}
        )
        self.assertIn("DB_HOST=db.dev.example.com", env["Value"])
        self.assertEqual(token["Value"], "demo-only-token-dev-2")
        self.assertEqual(self.ssm("GetParameters", Names=["/nope"]), {"Parameters": [], "InvalidParameters": ["/nope"]})

    def test_get_parameters_takes_ten_names_at_most(self):
        names = [found["Name"] for found in self.described(MaxResults=50)]
        self.assertEqual(len(self.ssm("GetParameters", Names=names[:10])["Parameters"]), 10)
        self.ssm_refuses("ValidationException", "GetParameters", Names=names[:11])
        self.ssm_refuses("ValidationException", "GetParameters", Names=[])
        self.ssm_refuses("ValidationException", "GetParameters")

    def test_get_parameter(self):
        name = "/dev/billing/max-retries"
        answer = self.ssm("GetParameter", Name=name)["Parameter"]
        self.assertEqual(
            set(answer), {"Name", "Type", "Value", "Version", "LastModifiedDate", "ARN", "DataType"}
        )
        self.assertEqual(
            (answer["Name"], answer["Type"], answer["Value"], answer["Version"], answer["DataType"]),
            (name, "String", "2", 1, "integer"),
        )
        self.assertEqual(answer["ARN"], f"arn:aws:ssm:us-east-1:{ACCOUNT}:parameter/dev/billing/max-retries")
        self.assertIsInstance(answer["LastModifiedDate"], (int, float))
        # AWS gives no message with this error, only its code.
        self.assertEqual(self.call("AmazonSSM.GetParameter", Name="/nope"), (400, {"__type": "ParameterNotFound"}))
        self.ssm_refuses("ValidationException", "GetParameter")

    def test_a_secure_string_is_readable_only_with_decryption(self):
        name = "/dev/shop/api-token"
        clear = self.ssm("GetParameter", Name=name, WithDecryption=True)["Parameter"]
        self.assertEqual((clear["Type"], clear["Value"]), ("SecureString", "demo-only-token-dev-2"))
        for hidden in (
            self.ssm("GetParameter", Name=name)["Parameter"],
            self.ssm("GetParameters", Names=[name])["Parameters"][0],
            self.ssm("GetParameterHistory", Name=name)["Parameters"][-1],
        ):
            self.assertTrue(hidden["Value"])
            self.assertNotIn("demo-only-token", hidden["Value"])
        # A parameter that is not a SecureString is readable either way.
        self.assertIn("APP_ENV=dev", self.ssm("GetParameter", Name="/dev/shop/env")["Parameter"]["Value"])

    def test_get_parameter_by_version(self):
        second = self.ssm("GetParameter", Name="/dev/shop/env:2")["Parameter"]
        self.assertEqual(
            (second["Name"], second["Version"], second["Selector"]), ("/dev/shop/env", 2, ":2")
        )
        self.assertIn("LEGACY_CART=true", second["Value"])
        self.assertNotIn("LEGACY_CART", self.value("/dev/shop/env"))
        both = self.ssm("GetParameters", Names=["/dev/shop/env:1", "/dev/shop/env:99"])
        self.assertEqual([found["Version"] for found in both["Parameters"]], [1])
        self.assertEqual(both["InvalidParameters"], ["/dev/shop/env:99"])
        message = self.ssm_refuses("ParameterVersionNotFound", "GetParameter", Name="/dev/shop/env:99")
        self.assertIn("version 99", message)

    def test_get_parameter_history_gives_pages_oldest_first(self):
        name = "/dev/shop/env"
        first = self.ssm("GetParameterHistory", Name=name, MaxResults=4)
        self.assertEqual([entry["Version"] for entry in first["Parameters"]], [1, 2, 3, 4])
        rest = self.ssm("GetParameterHistory", Name=name, MaxResults=4, NextToken=first["NextToken"])
        self.assertEqual([entry["Version"] for entry in rest["Parameters"]], [5, 6])
        self.assertNotIn("NextToken", rest)
        whole = self.ssm("GetParameterHistory", Name=name)
        self.assertEqual(len(whole["Parameters"]), 6)
        self.assertNotIn("NextToken", whole)
        entry = first["Parameters"][0]
        self.assertEqual(
            set(entry),
            {
                "Name",
                "Type",
                "LastModifiedDate",
                "LastModifiedUser",
                "Description",
                "Value",
                "Version",
                "Labels",
                "Tier",
                "Policies",
                "DataType",
            },
        )
        self.assertEqual((entry["Labels"], entry["Policies"]), ([], []))
        self.assertEqual((entry["LastModifiedUser"], entry["Type"]), (BOT, "String"))
        self.assertIn("LEGACY_CART=true", entry["Value"])

    def test_get_parameter_history_refuses(self):
        self.ssm_refuses("ParameterNotFound", "GetParameterHistory", Name="/nope")
        self.ssm_refuses("ValidationException", "GetParameterHistory", Name="/dev/shop/env", MaxResults=51)
        self.ssm_refuses("InvalidNextToken", "GetParameterHistory", Name="/dev/shop/env", NextToken="x")

    def test_the_history_of_a_secure_string_names_the_key_of_each_version(self):
        entries = self.history("/dev/shop/api-token")
        self.assertEqual(
            [entry["Value"] for entry in entries],
            ["demo-only-token-dev-1", "demo-only-token-dev-1", "demo-only-token-dev-2"],
        )
        self.assertEqual(
            [entry["KeyId"] for entry in entries], ["alias/aws/ssm", "alias/shop-key", "alias/shop-key"]
        )

    def test_delete_parameter(self):
        name = "/dev/shop/env"
        self.assertEqual(self.ssm("DeleteParameter", Name=name), {})
        self.ssm_refuses("ParameterNotFound", "GetParameter", Name=name)
        self.ssm_refuses("ParameterNotFound", "GetParameterHistory", Name=name)
        self.ssm_refuses("ParameterNotFound", "DeleteParameter", Name=name)
        self.assertEqual(len(self.described(MaxResults=50)), 28)
        self.assertEqual(self.names({"Key": "Name", "Values": [name]}), [])
        # A new parameter with that name starts again at version 1.
        again = self.ssm("PutParameter", Name=name, Value="X=1", Type="String")
        self.assertEqual(again["Version"], 1)
        self.assertEqual(len(self.history(name)), 1)


class MadeUpDataTest(StandInTest):
    """The data that the stand-in starts with."""

    MAIN = ("shop/env", "shop/feature-flags", "billing/env")

    def test_parameters_of_two_products_in_four_environments(self):
        every = [found["Name"] for found in self.described(MaxResults=50)]
        # A third product, ledger, has one account for each environment. It has its own tests.
        self.assertEqual([name for name in every if name.startswith("/ledger/")], list(LEDGER))
        names = [name for name in every if name not in LEDGER]
        self.assertEqual(len(names), 26)
        in_every_environment = (
            "shop/env",
            "shop/feature-flags",
            "shop/allowed-origins",
            "shop/api-token",
            "billing/env",
        )
        for env in ENVIRONMENTS:
            for name in in_every_environment:
                self.assertIn(f"/{env}/{name}", names)
        self.assertEqual({name.split("/")[1] for name in names}, set(ENVIRONMENTS))
        self.assertEqual({name.split("/")[2] for name in names}, {"shop", "billing"})

    def test_the_environments_differ_as_real_ones_do(self):
        env = {name: lines_of(self.value(f"/{name}/shop/env")) for name in ENVIRONMENTS}
        for name in ENVIRONMENTS:
            self.assertTrue(12 <= len(env[name]) <= 20, env[name])
            self.assertEqual(env[name]["APP_ENV"], name)
            self.assertEqual(env[name]["DB_HOST"], f"db.{name}.example.com")
            self.assertEqual(env[name]["DEBUG"], "true" if name == "dev" else "false")
        # Two keys are in dev and not yet in qa, and one key is only in prod.
        self.assertEqual(set(env["dev"]) - set(env["qa"]), {"NEW_CHECKOUT_ENABLED", "SEARCH_API_URL"})
        self.assertEqual(set(env["qa"]) - set(env["dev"]), set())
        self.assertEqual(set(env["qa"]), set(env["uat"]))
        self.assertEqual(set(env["prod"]) - set(env["uat"]), {"CDN_URL"})
        self.assertNotEqual(env["prod"]["PAYMENT_API_URL"], env["uat"]["PAYMENT_API_URL"])

    def test_the_special_parameters(self):
        for env in ENVIRONMENTS:
            flags = self.metadata(f"/{env}/shop/feature-flags")
            self.assertEqual((flags["DataType"], flags["Tier"]), ("json", "Advanced"))
            self.assertIsInstance(json.loads(self.value(f"/{env}/shop/feature-flags")), dict)
            origins = self.metadata(f"/{env}/shop/allowed-origins")
            self.assertEqual(origins["Type"], "StringList")
            self.assertGreaterEqual(len(self.value(f"/{env}/shop/allowed-origins").split(",")), 2)
            token = self.metadata(f"/{env}/shop/api-token")
            self.assertEqual((token["Type"], token["KeyId"]), ("SecureString", "alias/shop-key"))
            self.assertEqual(self.metadata(f"/{env}/billing/max-retries")["DataType"], "integer")
        self.assertEqual(self.metadata("/dev/shop/maintenance-mode")["DataType"], "boolean")
        for found in self.described(MaxResults=50):
            self.assertTrue(found["Description"], found["Name"])

    def test_the_main_parameters_have_a_history_by_several_people(self):
        now = time.time()
        for env in ENVIRONMENTS:
            for name in self.MAIN:
                with self.subTest(name=f"/{env}/{name}"):
                    history = self.history(f"/{env}/{name}")
                    self.assertTrue(3 <= len(history) <= 8, len(history))
                    self.assertEqual(
                        [entry["Version"] for entry in history], list(range(1, len(history) + 1))
                    )
                    dates = [entry["LastModifiedDate"] for entry in history]
                    self.assertEqual(dates, sorted(set(dates)))
                    self.assertLess(dates[-1], now)
                    self.assertGreater(len({entry["LastModifiedUser"] for entry in history}), 1)
                    self.assertGreater(len({entry["Value"] for entry in history}), 1)

    def test_both_kinds_of_user_wrote_the_history(self):
        users = set()
        for found in self.described(MaxResults=50):
            users.update(entry["LastModifiedUser"] for entry in self.history(found["Name"]))
        with self.second_account():
            others = {entry["LastModifiedUser"] for name in LEDGER for entry in self.history(name)}
        # Nobody of the second account wrote in the first, and nobody of the first in the second.
        self.assertTrue(all(f"::{SECOND_ACCOUNT}:" in user for user in others), others)
        self.assertIn(MAYA, users)
        self.assertIn(BOT, users)
        people = {user for user in users if ":assumed-role/AWSReservedSSO_" in user}
        self.assertGreaterEqual(len(people), 3)
        self.assertEqual(users - people, {BOT})
        for person in people:
            self.assertRegex(person, rf"^arn:aws:sts::{ACCOUNT}:assumed-role/[A-Za-z0-9_]+/[a-z.]+@example\.com$")
        for env in ENVIRONMENTS:
            writers = {entry["LastModifiedUser"] for entry in self.history(f"/{env}/shop/env")}
            self.assertIn(BOT, writers)
            self.assertTrue(writers & people)

    def test_the_last_changes_are_minutes_hours_days_and_months_old(self):
        now = time.time()
        ages = [now - found["LastModifiedDate"] for found in self.described(MaxResults=50)]
        hour, month = 3600, 30 * DAY
        self.assertTrue(any(age < hour for age in ages))
        self.assertTrue(any(hour <= age < DAY for age in ages))
        self.assertTrue(any(DAY <= age < month for age in ages))
        self.assertTrue(any(age >= month for age in ages))
        # The times are counted back from the start of the stand-in.
        newest = now - self.metadata("/dev/shop/env")["LastModifiedDate"]
        self.assertTrue(12 * 60 <= newest < 12 * 60 + 120, newest)
        oldest = now - self.history("/dev/shop/env")[0]["LastModifiedDate"]
        self.assertTrue(150 * DAY <= oldest < 150 * DAY + 120, oldest)

    def test_later_versions_change_add_and_remove_a_few_lines(self):
        history = [lines_of(entry["Value"]) for entry in self.history("/dev/shop/env")]
        added, removed, changed = set(), set(), set()
        for old, new in zip(history, history[1:]):
            now_added, now_removed = set(new) - set(old), set(old) - set(new)
            now_changed = {key for key in set(old) & set(new) if old[key] != new[key]}
            # A few lines, not a new file.
            self.assertTrue(1 <= len(now_added | now_removed | now_changed) <= 4)
            added |= now_added
            removed |= now_removed
            changed |= now_changed
        self.assertTrue(added)
        self.assertEqual(removed, {"LEGACY_CART"})
        self.assertEqual(changed, {"DB_POOL_SIZE", "SESSION_TTL_MINUTES"})

    def test_one_version_changes_the_description_and_one_the_type(self):
        descriptions = [entry["Description"] for entry in self.history("/dev/shop/env")]
        self.assertEqual(len(set(descriptions)), 2)
        self.assertNotEqual(descriptions[1], descriptions[2])
        types = [entry["Type"] for entry in self.history("/dev/shop/allowed-origins")]
        self.assertEqual(types, ["String", "StringList", "StringList"])
        # And one version changes the data type and the tier.
        flags = self.history("/dev/shop/feature-flags")
        self.assertEqual([entry["DataType"] for entry in flags], ["text", "json", "json", "json"])
        self.assertEqual([entry["Tier"] for entry in flags], ["Standard", "Advanced", "Advanced", "Advanced"])

    def test_the_secrets(self):
        secrets = self.state()["secrets"]
        self.assertEqual(
            sorted(secrets),
            [
                "dev/shop/db",
                "dev/shop/old-smtp",
                "dev/shop/webhook-token",
                "ledger/db",
                "prod/billing/api",
                "prod/billing/license-file",
                "prod/shop/db",
                "qa/shop/db",
                "uat/shop/db",
            ],
        )
        for env in ENVIRONMENTS:
            login = json.loads(secrets[f"{env}/shop/db"]["SecretString"])
            self.assertEqual(set(login), {"username", "password", "host", "port", "dbname"})
            self.assertRegex(login["password"], r"^demo-only-password-[0-9]+$")
            self.assertEqual((login["host"], login["port"]), (f"db.{env}.example.com", 5432))
        # One secret is plain text, and one more holds JSON.
        with self.assertRaises(ValueError):
            json.loads(secrets["dev/shop/webhook-token"]["SecretString"])
        self.assertIsInstance(json.loads(secrets["prod/billing/api"]["SecretString"]), dict)
        deleted = [name for name, secret in secrets.items() if secret["DeletedDate"]]
        self.assertEqual(deleted, ["dev/shop/old-smtp"])
        binary = [name for name, secret in secrets.items() if secret["SecretBinary"]]
        self.assertEqual(binary, ["prod/billing/license-file"])
        for name, secret in secrets.items():
            with self.subTest(name=name):
                self.assertTrue(secret["Description"])
                self.assertIn("team", {tag["Key"] for tag in secret["Tags"]})
                self.assertTrue(2 <= len(secret["Versions"]) <= 4)
                values = [version["SecretString"] or version["SecretBinary"] for version in secret["Versions"]]
                self.assertGreater(len(set(values)), 1)
                dates = [version["CreatedDate"] for version in secret["Versions"]]
                self.assertEqual(dates, sorted(set(dates)))


class NothingRealTest(StandInTest):
    """Every value is made up, and it shows."""

    options = ("--with-denied",)

    def everything(self):
        """All that both accounts store and all the ids that they give out, as one text."""

        def of_this_account():
            return [
                self.described(MaxResults=50),
                self.listed_secrets(IncludePlannedDeletion=True),
                [self.history(found["Name"]) for found in self.described(MaxResults=50) if "denied" not in found["Name"]],
            ]

        answers = [self.state(), self.state(account="second"), of_this_account()]
        with self.second_account():
            answers.append(of_this_account())
        return json.dumps(answers, ensure_ascii=False)

    def test_nothing_looks_like_a_real_credential(self):
        texts = {"the data": self.everything(), "mock_aws.py": SCRIPT.read_text(encoding="utf-8")}
        for where, text in texts.items():
            for start in LOOKS_REAL:
                self.assertNotIn(start, text, f"{where} holds text that looks like a real credential")

    def test_every_host_is_under_example_com(self):
        text = self.everything()
        hosts = set(re.findall(r"[a-z][a-z0-9+.-]*://([^/:?#\s\"\\,]+)", text))
        hosts |= set(re.findall(r"@([A-Za-z0-9.-]+)", text))
        hosts |= set(re.findall(r"[A-Z_]*HOST=([^\\\s\"]+)", text))
        hosts |= set(re.findall(r'\\"host\\":\\"([^\\"]+)', text))
        self.assertGreater(len(hosts), 20)
        for host in sorted(hosts):
            self.assertTrue(host == "example.com" or host.endswith(".example.com"), host)

    def test_every_secret_value_says_that_it_is_for_a_demo(self):
        for account in ("first", "second"):
            state = self.state(account=account)
            self.assertTrue(state["secrets"])
            for name, secret in state["secrets"].items():
                for version in secret["Versions"]:
                    text = version["SecretString"]
                    if text is None:
                        self.assertIn(b"made-up", base64.b64decode(version["SecretBinary"]))
                        continue
                    with self.subTest(account=account, name=name):
                        self.assertIn("demo-only-", text)
            secure = [found for found in state["parameters"].items() if found[1]["Type"] == "SecureString"]
            self.assertTrue(secure)
            for name, parameter in secure:
                for version in parameter["History"]:
                    self.assertTrue(version["Value"].startswith("demo-only-"), name)


class SecretsTest(StandInTest):
    """Secrets Manager: versions, staging labels and deletion."""

    def test_list_secrets_shows_a_deleted_secret_only_when_asked(self):
        usual = self.listed_secrets()
        self.assertEqual(len(usual), 8)
        self.assertNotIn("dev/shop/old-smtp", [secret["Name"] for secret in usual])
        self.assertTrue(all("DeletedDate" not in secret for secret in usual))
        every = {secret["Name"]: secret for secret in self.listed_secrets(IncludePlannedDeletion=True)}
        self.assertEqual(len(every), 9)
        self.assertIsInstance(every["dev/shop/old-smtp"]["DeletedDate"], (int, float))
        self.assertAlmostEqual(every["dev/shop/old-smtp"]["DeletedDate"], time.time() - 3 * DAY, delta=120)

    def test_list_secrets_gives_pages(self):
        names, sizes, token = [], [], None
        while True:
            body = {"MaxResults": 3, "IncludePlannedDeletion": True}
            if token:
                body["NextToken"] = token
            answer = self.sm("ListSecrets", **body)
            sizes.append(len(answer["SecretList"]))
            names += [secret["Name"] for secret in answer["SecretList"]]
            token = answer.get("NextToken")
            if not token:
                break
        self.assertEqual(sizes, [3, 3, 3])
        self.assertEqual(len(set(names)), 9)
        self.assertNotIn("NextToken", self.sm("ListSecrets"))
        self.sm_refuses("InvalidNextTokenException", "ListSecrets", NextToken="not a token")
        self.sm_refuses("ValidationException", "ListSecrets", MaxResults=101)

    def test_list_secrets_gives_the_details_but_no_value(self):
        listed = {secret["Name"]: secret for secret in self.listed_secrets()}
        secret = listed["prod/shop/db"]
        self.assertEqual(
            set(secret),
            {
                "ARN",
                "Name",
                "Description",
                "KmsKeyId",
                "LastChangedDate",
                "LastAccessedDate",
                "Tags",
                "SecretVersionsToStages",
                "CreatedDate",
            },
        )
        self.assertRegex(
            secret["ARN"], rf"^arn:aws:secretsmanager:us-east-1:{ACCOUNT}:secret:prod/shop/db-[A-Za-z0-9]{{6}}$"
        )
        self.assertEqual(secret["KmsKeyId"], "alias/shop-key")
        self.assertEqual(
            secret["Tags"],
            [
                {"Key": "team", "Value": "shop"},
                {"Key": "env", "Value": "prod"},
                {"Key": "owner", "Value": "platform"},
            ],
        )
        self.assertEqual(
            sorted(sum(secret["SecretVersionsToStages"].values(), [])), ["AWSCURRENT", "AWSPREVIOUS"]
        )
        for date in ("CreatedDate", "LastChangedDate", "LastAccessedDate"):
            self.assertIsInstance(secret[date], (int, float))
        self.assertLess(secret["CreatedDate"], secret["LastChangedDate"])
        # A secret without a key of its own names none: AWS then uses its default key.
        self.assertNotIn("KmsKeyId", listed["dev/shop/db"])

    def test_list_secrets_sorts_newest_first_unless_asked(self):
        created = [secret["CreatedDate"] for secret in self.listed_secrets()]
        self.assertEqual(created, sorted(created, reverse=True))
        by_name = [secret["Name"] for secret in self.listed_secrets(SortBy="name", SortOrder="asc")]
        self.assertEqual(by_name, sorted(by_name))
        self.sm_refuses("InvalidParameterException", "ListSecrets", Filters=[{"Key": "name", "Values": ["dev"]}])

    def test_describe_secret(self):
        described = self.sm("DescribeSecret", SecretId="dev/shop/db")
        self.assertEqual(described["Name"], "dev/shop/db")
        self.assertEqual(described["Description"], "Database login of the shop service (dev)")
        self.assertNotIn("SecretString", described)
        stages = described["VersionIdsToStages"]
        self.assertEqual(sorted(sum(stages.values(), [])), ["AWSCURRENT", "AWSPREVIOUS"])
        # The ARN names the same secret.
        self.assertEqual(self.sm("DescribeSecret", SecretId=described["ARN"]), described)
        self.sm_refuses("ResourceNotFoundException", "DescribeSecret", SecretId="nope")
        self.sm_refuses("ValidationException", "DescribeSecret")

    def test_get_secret_value(self):
        answer = self.sm("GetSecretValue", SecretId="dev/shop/db")
        self.assertEqual(
            set(answer), {"ARN", "Name", "VersionId", "SecretString", "VersionStages", "CreatedDate"}
        )
        self.assertEqual(answer["VersionStages"], ["AWSCURRENT"])
        self.assertEqual(answer["VersionId"], version_with(self.stages("dev/shop/db"), "AWSCURRENT"))
        self.assertEqual(json.loads(answer["SecretString"])["password"], "demo-only-password-3")
        self.assertEqual(self.sm("GetSecretValue", SecretId=answer["ARN"])["Name"], "dev/shop/db")

    def test_a_read_of_a_secret_is_recorded_by_the_day(self):
        name = "uat/shop/db"
        self.assertNotIn("LastAccessedDate", self.sm("DescribeSecret", SecretId=name))
        self.sm("GetSecretValue", SecretId=name)
        read = self.sm("DescribeSecret", SecretId=name)["LastAccessedDate"]
        # AWS keeps the day, at midnight UTC, and not the time.
        self.assertEqual(read % DAY, 0)
        self.assertTrue(0 <= time.time() - read < DAY + 60, read)
        versions = self.sm("ListSecretVersionIds", SecretId=name)["Versions"]
        self.assertEqual(versions[0]["LastAccessedDate"], read)
        self.assertNotIn("LastAccessedDate", versions[1])

    def test_get_secret_value_by_version_and_by_label(self):
        name = "dev/shop/db"
        stages = self.stages(name)
        current, previous = version_with(stages, "AWSCURRENT"), version_with(stages, "AWSPREVIOUS")
        by_label = self.sm("GetSecretValue", SecretId=name, VersionStage="AWSPREVIOUS")
        self.assertEqual((by_label["VersionId"], by_label["VersionStages"]), (previous, ["AWSPREVIOUS"]))
        self.assertIn("demo-only-password-2", by_label["SecretString"])
        by_id = self.sm("GetSecretValue", SecretId=name, VersionId=current)
        self.assertIn("demo-only-password-3", by_id["SecretString"])
        self.sm("GetSecretValue", SecretId=name, VersionId=previous, VersionStage="AWSPREVIOUS")
        self.sm_refuses(
            "InvalidRequestException", "GetSecretValue", SecretId=name, VersionId=previous, VersionStage="AWSCURRENT"
        )
        self.sm_refuses("ResourceNotFoundException", "GetSecretValue", SecretId=name, VersionId="no-such-version")
        self.sm_refuses("ResourceNotFoundException", "GetSecretValue", SecretId=name, VersionStage="NOPE")
        message = self.sm_refuses("ResourceNotFoundException", "GetSecretValue", SecretId="nope")
        self.assertIn("can't find the specified secret", message)

    def test_put_secret_value_moves_the_staging_labels(self):
        name = "dev/shop/db"
        before = self.stages(name)
        was_current = version_with(before, "AWSCURRENT")
        was_previous = version_with(before, "AWSPREVIOUS")
        answer = self.sm("PutSecretValue", SecretId=name, SecretString="demo-only-new-value")
        new = answer["VersionId"]
        self.assertNotIn(new, before)
        self.assertEqual((answer["Name"], answer["VersionStages"]), (name, ["AWSCURRENT"]))
        # The version that was previous has no label any more.
        self.assertEqual(self.stages(name), {new: ["AWSCURRENT"], was_current: ["AWSPREVIOUS"]})
        self.assertEqual(self.sm("GetSecretValue", SecretId=name)["SecretString"], "demo-only-new-value")
        previous = self.sm("GetSecretValue", SecretId=name, VersionStage="AWSPREVIOUS")
        self.assertEqual(previous["VersionId"], was_current)
        self.assertIn("demo-only-password-3", previous["SecretString"])
        # It can still be read by its id.
        old = self.sm("GetSecretValue", SecretId=name, VersionId=was_previous)
        self.assertIn("demo-only-password-2", old["SecretString"])
        self.sm_refuses("InvalidRequestException", "PutSecretValue", SecretId=name)
        self.sm_refuses("ResourceNotFoundException", "PutSecretValue", SecretId="nope", SecretString="x")

    def test_list_secret_version_ids(self):
        name = "prod/shop/db"
        labelled = self.sm("ListSecretVersionIds", SecretId=name)
        self.assertEqual(
            [version["VersionStages"] for version in labelled["Versions"]], [["AWSCURRENT"], ["AWSPREVIOUS"]]
        )
        every = self.sm("ListSecretVersionIds", SecretId=name, IncludeDeprecated=True)
        self.assertEqual(every["Name"], name)
        self.assertIn(":secret:prod/shop/db-", every["ARN"])
        self.assertEqual(len(every["Versions"]), 4)
        # A version without a label names no labels at all.
        self.assertEqual(["VersionStages" in version for version in every["Versions"]], [True, True, False, False])
        dates = [version["CreatedDate"] for version in every["Versions"]]
        self.assertEqual(dates, sorted(dates, reverse=True))
        self.assertEqual(every["Versions"][0]["KmsKeyIds"], ["alias/shop-key"])
        first = self.sm("ListSecretVersionIds", SecretId=name, IncludeDeprecated=True, MaxResults=3)
        self.assertEqual(len(first["Versions"]), 3)
        rest = self.sm(
            "ListSecretVersionIds",
            SecretId=name,
            IncludeDeprecated=True,
            MaxResults=3,
            NextToken=first["NextToken"],
        )
        self.assertEqual(len(rest["Versions"]), 1)
        self.assertNotIn("NextToken", rest)
        self.sm_refuses("ResourceNotFoundException", "ListSecretVersionIds", SecretId="nope")

    def test_a_request_token_becomes_the_version_id_and_makes_a_retry_safe(self):
        name, token = "dev/shop/db", "11111111-2222-3333-4444-555555555555"
        first = self.sm("PutSecretValue", SecretId=name, SecretString="demo-only-a", ClientRequestToken=token)
        self.assertEqual(first["VersionId"], token)
        again = self.sm("PutSecretValue", SecretId=name, SecretString="demo-only-a", ClientRequestToken=token)
        self.assertEqual(again, first)
        self.assertEqual(self.version_count(name), 4)
        self.sm_refuses(
            "ResourceExistsException", "PutSecretValue", SecretId=name, SecretString="demo-only-b", ClientRequestToken=token
        )
        self.sm_refuses(
            "ValidationException", "PutSecretValue", SecretId=name, SecretString="demo-only-b", ClientRequestToken="short"
        )

    def test_create_secret(self):
        name, token = "dev/billing/db", "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
        tags = [{"Key": "team", "Value": "billing"}, {"Key": "env", "Value": "dev"}]
        answer = self.sm(
            "CreateSecret",
            Name=name,
            SecretString="demo-only-value",
            Description="Database login of the billing service (dev)",
            KmsKeyId="alias/billing-key",
            Tags=tags,
            ClientRequestToken=token,
        )
        self.assertEqual((answer["Name"], answer["VersionId"]), (name, token))
        self.assertRegex(
            answer["ARN"], rf"^arn:aws:secretsmanager:us-east-1:{ACCOUNT}:secret:dev/billing/db-[A-Za-z0-9]{{6}}$"
        )
        described = self.sm("DescribeSecret", SecretId=name)
        self.assertEqual(described["ARN"], answer["ARN"])
        self.assertEqual(described["Description"], "Database login of the billing service (dev)")
        self.assertEqual((described["KmsKeyId"], described["Tags"]), ("alias/billing-key", tags))
        self.assertEqual(described["VersionIdsToStages"], {token: ["AWSCURRENT"]})
        self.assertAlmostEqual(described["CreatedDate"], time.time(), delta=60)
        self.assertEqual(self.sm("GetSecretValue", SecretId=name)["SecretString"], "demo-only-value")
        self.assertIn(name, self.secret_names())

    def test_create_secret_without_a_token_makes_its_own_version_id(self):
        answer = self.sm("CreateSecret", Name="dev/billing/db", SecretString="demo-only-value")
        self.assertRegex(answer["VersionId"], r"^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$")
        described = self.sm("DescribeSecret", SecretId="dev/billing/db")
        self.assertNotIn("Description", described)
        self.assertEqual(described["Tags"], [])

    def test_create_secret_refuses_a_name_that_is_taken(self):
        message = self.sm_refuses("ResourceExistsException", "CreateSecret", Name="dev/shop/db", SecretString="x")
        self.assertIn("already exists", message)
        self.assertIn("demo-only-password-3", self.sm("GetSecretValue", SecretId="dev/shop/db")["SecretString"])
        # Also the name of a secret that waits for its deletion.
        message = self.sm_refuses("InvalidRequestException", "CreateSecret", Name="dev/shop/old-smtp", SecretString="x")
        self.assertIn("scheduled for deletion", message)
        self.sm_refuses("InvalidParameterException", "CreateSecret", Name="a name with spaces", SecretString="x")
        self.sm_refuses("ValidationException", "CreateSecret", SecretString="x")

    def test_a_secret_scheduled_for_deletion_refuses_reads_and_writes(self):
        name = "dev/shop/old-smtp"
        refused = (
            ("GetSecretValue", {}),
            ("PutSecretValue", {"SecretString": "demo-only-x"}),
            ("UpdateSecret", {"Description": "x"}),
            ("TagResource", {"Tags": [{"Key": "a", "Value": "b"}]}),
            ("UpdateSecretVersionStage", {"VersionStage": "AWSCURRENT"}),
        )
        for operation, more in refused:
            with self.subTest(operation=operation):
                message = self.sm_refuses("InvalidRequestException", operation, SecretId=name, **more)
                self.assertIn("marked for deletion", message)
        # It can still be looked at.
        self.assertIn("DeletedDate", self.sm("DescribeSecret", SecretId=name))
        self.assertEqual(self.version_count(name), 2)

    def test_delete_secret_and_restore_secret(self):
        name = "qa/shop/db"
        now = time.time()
        answer = self.sm("DeleteSecret", SecretId=name, RecoveryWindowInDays=7)
        self.assertEqual(answer["Name"], name)
        self.assertAlmostEqual(answer["DeletionDate"], now + 7 * DAY, delta=60)
        self.assertNotIn(name, self.secret_names())
        listed = {secret["Name"]: secret for secret in self.listed_secrets(IncludePlannedDeletion=True)}
        self.assertAlmostEqual(listed[name]["DeletedDate"], now, delta=60)
        self.sm_refuses("InvalidRequestException", "GetSecretValue", SecretId=name)
        self.sm_refuses("InvalidRequestException", "DeleteSecret", SecretId=name)

        restored = self.sm("RestoreSecret", SecretId=name)
        self.assertEqual((restored["Name"], restored["ARN"]), (name, answer["ARN"]))
        self.assertIn(name, self.secret_names())
        self.assertNotIn("DeletedDate", self.sm("DescribeSecret", SecretId=name))
        self.assertIn("demo-only-password-2", self.sm("GetSecretValue", SecretId=name)["SecretString"])
        self.sm_refuses("ResourceNotFoundException", "RestoreSecret", SecretId="nope")

    def test_delete_secret_waits_thirty_days_unless_told(self):
        answer = self.sm("DeleteSecret", SecretId="qa/shop/db")
        self.assertAlmostEqual(answer["DeletionDate"], time.time() + 30 * DAY, delta=60)
        for days in (6, 31, "7"):
            self.sm_refuses("InvalidParameterException", "DeleteSecret", SecretId="uat/shop/db", RecoveryWindowInDays=days)
        self.sm_refuses("ResourceNotFoundException", "DeleteSecret", SecretId="nope")

    def test_delete_secret_without_recovery(self):
        name = "qa/shop/db"
        self.sm_refuses(
            "InvalidParameterException",
            "DeleteSecret",
            SecretId=name,
            ForceDeleteWithoutRecovery=True,
            RecoveryWindowInDays=7,
        )
        self.sm("DeleteSecret", SecretId=name, ForceDeleteWithoutRecovery=True)
        self.assertNotIn(name, self.secret_names(IncludePlannedDeletion=True))
        self.sm_refuses("ResourceNotFoundException", "DescribeSecret", SecretId=name)
        self.sm_refuses("ResourceNotFoundException", "RestoreSecret", SecretId=name)
        # AWS does not complain when the secret is not there.
        self.sm("DeleteSecret", SecretId=name, ForceDeleteWithoutRecovery=True)
        # The name is free again at once.
        self.sm("CreateSecret", Name=name, SecretString="demo-only-again")
        # A secret that waits for its deletion can be removed for good.
        self.sm("DeleteSecret", SecretId="dev/shop/old-smtp", ForceDeleteWithoutRecovery=True)
        self.assertNotIn("dev/shop/old-smtp", self.secret_names(IncludePlannedDeletion=True))

    def test_a_binary_secret_has_bytes_and_no_text(self):
        answer = self.sm("GetSecretValue", SecretId="prod/billing/license-file")
        self.assertNotIn("SecretString", answer)
        data = base64.b64decode(answer["SecretBinary"], validate=True)
        with self.assertRaises(UnicodeDecodeError):
            data.decode("utf-8")
        self.assertNotIn("SecretBinary", self.sm("GetSecretValue", SecretId="dev/shop/db"))

        sent = base64.b64encode(b"\x00\x01 made-up bytes \xff").decode()
        self.sm("CreateSecret", Name="dev/shop/blob", SecretBinary=sent)
        read = self.sm("GetSecretValue", SecretId="dev/shop/blob")
        self.assertEqual(read["SecretBinary"], sent)
        self.assertNotIn("SecretString", read)
        self.sm_refuses(
            "InvalidParameterException", "PutSecretValue", SecretId="dev/shop/blob", SecretString="x", SecretBinary=sent
        )

    def test_update_secret(self):
        name = "dev/shop/db"
        answer = self.sm("UpdateSecret", SecretId=name, Description="A new description", KmsKeyId="alias/shop-key")
        # No value was sent, so no version was made.
        self.assertNotIn("VersionId", answer)
        self.assertEqual(self.version_count(name), 3)
        described = self.sm("DescribeSecret", SecretId=name)
        self.assertEqual(
            (described["Description"], described["KmsKeyId"]), ("A new description", "alias/shop-key")
        )
        answer = self.sm("UpdateSecret", SecretId=name, SecretString="demo-only-updated")
        self.assertEqual(self.stages(name)[answer["VersionId"]], ["AWSCURRENT"])
        self.assertEqual(self.version_count(name), 4)
        self.assertEqual(self.sm("GetSecretValue", SecretId=name)["SecretString"], "demo-only-updated")
        self.assertEqual(self.sm("DescribeSecret", SecretId=name)["Description"], "A new description")
        self.sm_refuses("ResourceNotFoundException", "UpdateSecret", SecretId="nope", Description="x")

    def test_tag_resource(self):
        name = "dev/shop/db"
        new = [{"Key": "env", "Value": "development"}, {"Key": "cost", "Value": "shop"}]
        self.assertEqual(self.sm("TagResource", SecretId=name, Tags=new), {})
        tags = {tag["Key"]: tag["Value"] for tag in self.sm("DescribeSecret", SecretId=name)["Tags"]}
        # A tag with a key that was there replaces it.
        self.assertEqual(tags, {"team": "shop", "env": "development", "cost": "shop"})
        self.sm_refuses("ValidationException", "TagResource", SecretId=name, Tags=[])
        self.sm_refuses("ResourceNotFoundException", "TagResource", SecretId="nope", Tags=new)

    def test_update_secret_version_stage_moves_a_label(self):
        name = "dev/shop/db"
        stages = self.stages(name)
        current, previous = version_with(stages, "AWSCURRENT"), version_with(stages, "AWSPREVIOUS")
        # A label that is in use moves only when the request names the version it leaves.
        message = self.sm_refuses(
            "InvalidParameterException",
            "UpdateSecretVersionStage",
            SecretId=name,
            VersionStage="AWSCURRENT",
            MoveToVersionId=previous,
        )
        self.assertIn("RemoveFromVersionId", message)
        answer = self.sm(
            "UpdateSecretVersionStage",
            SecretId=name,
            VersionStage="AWSCURRENT",
            RemoveFromVersionId=current,
            MoveToVersionId=previous,
        )
        self.assertEqual(answer["Name"], name)
        # AWSPREVIOUS follows by itself.
        self.assertEqual(self.stages(name), {previous: ["AWSCURRENT"], current: ["AWSPREVIOUS"]})
        self.assertIn("demo-only-password-2", self.sm("GetSecretValue", SecretId=name)["SecretString"])

    def test_update_secret_version_stage_with_a_label_of_your_own(self):
        name = "dev/shop/db"
        current = version_with(self.stages(name), "AWSCURRENT")
        move = {"SecretId": name, "VersionStage": "REVIEWED"}
        self.sm("UpdateSecretVersionStage", MoveToVersionId=current, **move)
        self.assertEqual(self.stages(name)[current], ["AWSCURRENT", "REVIEWED"])
        self.assertEqual(self.sm("GetSecretValue", SecretId=name, VersionStage="REVIEWED")["VersionId"], current)
        self.sm("UpdateSecretVersionStage", RemoveFromVersionId=current, **move)
        self.assertEqual(self.stages(name)[current], ["AWSCURRENT"])

    def test_update_secret_version_stage_refuses(self):
        name = "dev/shop/db"
        stages = self.stages(name)
        current, previous = version_with(stages, "AWSCURRENT"), version_with(stages, "AWSPREVIOUS")
        refused = (
            # AWSCURRENT can move, and it can't be taken away.
            ("InvalidParameterException", {"VersionStage": "AWSCURRENT", "RemoveFromVersionId": current}),
            ("InvalidParameterException", {"VersionStage": "AWSCURRENT", "RemoveFromVersionId": previous}),
            ("InvalidParameterException", {"VersionStage": "AWSCURRENT"}),
            ("ResourceNotFoundException", {"VersionStage": "AWSCURRENT", "MoveToVersionId": "no-such-version"}),
            ("ValidationException", {"MoveToVersionId": current}),
        )
        for code, more in refused:
            with self.subTest(more=more):
                self.sm_refuses(code, "UpdateSecretVersionStage", SecretId=name, **more)
        self.assertEqual(self.stages(name), stages)


class CallerTest(StandInTest):
    """STS (Security Token Service) says who you are, in XML."""

    def test_get_caller_identity(self):
        status, root = self.who_am_i()
        self.assertEqual(status, 200)
        self.assertEqual(local_name(root), "GetCallerIdentityResponse")
        # The AWS SDK reads the first element, so the result has to come first.
        result = root[0]
        self.assertEqual(local_name(result), "GetCallerIdentityResult")
        fields = {local_name(field): field.text for field in result}
        self.assertEqual(fields["Account"], ACCOUNT)
        self.assertEqual(fields["Arn"], CALLER)
        self.assertTrue(fields["UserId"])

    def test_another_action_is_refused(self):
        status, headers, xml = self.post("Action=GetSessionToken&Version=2011-06-15", headers=FORM)
        root = ElementTree.fromstring(xml)
        self.assertEqual((status, local_name(root)), (400, "ErrorResponse"))
        error = {local_name(field): field.text for field in root[0]}
        self.assertEqual(error["Code"], "InvalidAction")
        self.assertIn("GetSessionToken", error["Message"])


class TwoAccountsTest(StandInTest):
    """The stand-in plays two AWS accounts. The access key id of a request chooses one."""

    def account_of(self, headers):
        status, _, xml = self.post(WHO_AM_I, headers=dict(FORM, **headers))
        self.assertEqual(status, 200)
        fields = {local_name(field): field.text for field in ElementTree.fromstring(xml)[0]}
        self.assertEqual(fields["Arn"], f"arn:aws:sts::{fields['Account']}:assumed-role/DemoAdmin/demo.user")
        return fields["Account"]

    def test_the_access_key_id_chooses_the_account(self):
        for access_key in ("second-testing", "second", "second/odd"):
            self.assertEqual(self.account_of(signed_by(access_key, service="sts")), SECOND_ACCOUNT)
        # Every other access key id is the first account, and so is a request that is not signed.
        for access_key in ("testing", "my-second-key", "Second-testing", "sec"):
            self.assertEqual(self.account_of(signed_by(access_key, service="sts")), ACCOUNT)
        self.assertEqual(self.account_of({}), ACCOUNT)
        self.assertEqual(self.account_of({"Authorization": "Bearer second-testing"}), ACCOUNT)

    def test_the_second_account_holds_the_ledger_items_and_nothing_else(self):
        with self.second_account():
            self.assertEqual([found["Name"] for found in self.described()], list(LEDGER))
            self.assertEqual(self.secret_names(IncludePlannedDeletion=True), ["ledger/db"])
            self.ssm_refuses("ParameterNotFound", "GetParameter", Name="/dev/shop/env")
            self.sm_refuses("ResourceNotFoundException", "GetSecretValue", SecretId="dev/shop/db")
        state = self.state(account="second")
        self.assertEqual(state["account"], SECOND_ACCOUNT)
        self.assertEqual(sorted(state["parameters"]), list(LEDGER))
        self.assertEqual(list(state["secrets"]), ["ledger/db"])
        # The first account has the same names, besides all that it had before.
        first = self.state()
        self.assertEqual(first["account"], ACCOUNT)
        self.assertEqual(len(first["parameters"]), 29)
        self.assertTrue(set(LEDGER) < set(first["parameters"]))
        self.assertIn("ledger/db", first["secrets"])

    def test_every_arn_carries_the_account_of_the_request(self):
        def arns():
            found = [entry["ARN"] for entry in self.described(MaxResults=50)]
            found.append(self.ssm("GetParameter", Name="/ledger/env")["Parameter"]["ARN"])
            found += [entry["ARN"] for entry in self.ssm("GetParameters", Names=list(LEDGER))["Parameters"]]
            found += [secret["ARN"] for secret in self.listed_secrets()]
            for operation in ("DescribeSecret", "GetSecretValue", "ListSecretVersionIds"):
                found.append(self.sm(operation, SecretId="ledger/db")["ARN"])
            self.ssm("PutParameter", Name="/t/arn", Value="x", Type="String")
            found.append(self.ssm("GetParameter", Name="/t/arn")["Parameter"]["ARN"])
            found.append(self.sm("CreateSecret", Name="t/arn", SecretString="demo-only-x")["ARN"])
            return found

        for arn in arns():
            self.assertEqual(arn.split(":")[4], ACCOUNT, arn)
        with self.second_account():
            theirs = arns()
        for arn in theirs:
            self.assertEqual(arn.split(":")[4], SECOND_ACCOUNT, arn)
        self.assertIn(f"arn:aws:ssm:us-east-1:{SECOND_ACCOUNT}:parameter/ledger/env", theirs)
        # A secret can be named by its ARN, in its own account only.
        ours = self.sm("DescribeSecret", SecretId="ledger/db")["ARN"]
        with self.second_account():
            arn = self.sm("DescribeSecret", SecretId="ledger/db")["ARN"]
            self.assertEqual(self.sm("DescribeSecret", SecretId=arn)["Name"], "ledger/db")
            self.sm_refuses("ResourceNotFoundException", "DescribeSecret", SecretId=ours)
            self.sm_refuses("ResourceNotFoundException", "GetSecretValue", SecretId=ours)
        self.assertEqual(self.sm("DescribeSecret", SecretId=ours)["Name"], "ledger/db")
        self.sm_refuses("ResourceNotFoundException", "GetSecretValue", SecretId=arn)

    def test_the_region_is_still_read_from_the_request(self):
        status, _, text = self.post(
            '{"Name": "/ledger/env"}', "AmazonSSM.GetParameter", headers=signed_by(SECOND_KEY, "eu-west-1")
        )
        self.assertEqual(status, 200)
        self.assertEqual(
            json.loads(text)["Parameter"]["ARN"], f"arn:aws:ssm:eu-west-1:{SECOND_ACCOUNT}:parameter/ledger/env"
        )

    def test_the_same_names_hold_dev_values_in_one_account_and_production_values_in_the_other(self):
        dev = lines_of(self.value("/ledger/env"))
        with self.second_account():
            prod = lines_of(self.value("/ledger/env"))
        self.assertEqual((dev["APP_ENV"], prod["APP_ENV"]), ("dev", "prod"))
        self.assertEqual((dev["DEBUG"], prod["DEBUG"]), ("true", "false"))
        # Other hosts.
        self.assertEqual(dev["DB_HOST"], "ledger-db.dev.example.com")
        self.assertEqual(prod["DB_HOST"], "ledger-db.example.com")
        self.assertEqual(dev["API_BASE_URL"], "https://ledger-api.dev.example.com")
        self.assertEqual(prod["API_BASE_URL"], "https://ledger-api.example.com")
        # Two keys are only in dev, and one key is only in production.
        self.assertEqual(set(dev) - set(prod), {"BATCH_EXPORT_ENABLED", "REPORTS_API_URL"})
        self.assertEqual(set(prod) - set(dev), {"READ_REPLICA_HOST"})
        shared = set(dev) & set(prod)
        self.assertTrue(12 <= len(shared) <= 20, shared)
        # Some lines are the same in both, and some differ.
        differ = {key for key in shared if dev[key] != prod[key]}
        self.assertTrue(4 <= len(differ) < len(shared), differ)
        self.assertEqual((dev["DB_NAME"], dev["PORT"]), (prod["DB_NAME"], prod["PORT"]))

    def test_the_ledger_parameters_are_of_the_same_kind_in_both_accounts(self):
        def kinds():
            found = {}
            for name in LEDGER:
                entry = self.metadata(name)
                self.assertTrue(entry["Description"])
                found[name] = (entry["Type"], entry["DataType"], entry["Tier"], entry.get("KeyId"))
            return found, {name: self.value(name) for name in LEDGER}

        dev_kinds, dev = kinds()
        with self.second_account():
            prod_kinds, prod = kinds()
        self.assertEqual(
            dev_kinds,
            {
                "/ledger/env": ("String", "text", "Standard", None),
                "/ledger/feature-flags": ("String", "json", "Advanced", None),
                "/ledger/api-token": ("SecureString", "text", "Standard", "alias/ledger-key"),
            },
        )
        self.assertEqual(prod_kinds, dev_kinds)
        for name in LEDGER:
            self.assertNotEqual(dev[name], prod[name], name)
        dev_flags, prod_flags = (json.loads(values["/ledger/feature-flags"]) for values in (dev, prod))
        self.assertEqual(set(dev_flags) - set(prod_flags), {"reports"})
        self.assertNotEqual(dev_flags["batch_export"], prod_flags["batch_export"])
        self.assertEqual(dev["/ledger/api-token"], "demo-only-token-ledger-dev-2")
        self.assertEqual(prod["/ledger/api-token"], "demo-only-token-ledger-prod-2")

    def test_a_secure_string_that_is_not_decrypted_differs_between_the_accounts(self):
        def not_decrypted():
            return self.ssm("GetParameter", Name="/ledger/api-token")["Parameter"]["Value"]

        dev = not_decrypted()
        with self.second_account():
            prod = not_decrypted()
        self.assertNotEqual(dev, prod)
        for value in (dev, prod):
            self.assertRegex(value, "^demo-ciphertext-[0-9a-f]{24}$")

    def test_each_account_has_a_history_by_its_own_people(self):
        def writers():
            found = {}
            for name in LEDGER:
                history = self.history(name)
                self.assertTrue(2 <= len(history) <= 4, name)
                self.assertEqual([entry["Version"] for entry in history], list(range(1, len(history) + 1)))
                dates = [entry["LastModifiedDate"] for entry in history]
                self.assertEqual(dates, sorted(set(dates)))
                self.assertGreater(len({entry["Value"] for entry in history}), 1)
                found[name] = [entry["LastModifiedUser"] for entry in history]
            return found

        ours = writers()
        with self.second_account():
            theirs = writers()
        for account, found in ((ACCOUNT, ours), (SECOND_ACCOUNT, theirs)):
            users = {user for names in found.values() for user in names}
            for user in users:
                self.assertEqual(user.split(":")[4], account, user)
            people = {user for user in users if ":assumed-role/AWSReservedSSO_" in user}
            self.assertGreaterEqual(len(people), 2)
            self.assertEqual(users - people, {f"arn:aws:iam::{account}:user/deploy-bot"})
            for person in people:
                self.assertRegex(person, r"/[a-z.]+@example\.com$")
        # Other people work in the second account.
        self.assertFalse(
            {user.rpartition("/")[2] for user in sum(ours.values(), []) if "@" in user}
            & {user.rpartition("/")[2] for user in sum(theirs.values(), []) if "@" in user}
        )

    def test_the_ledger_secret(self):
        dev, prod = (self.state(account=account)["secrets"]["ledger/db"] for account in ("first", "second"))
        dev_login, prod_login = json.loads(dev["SecretString"]), json.loads(prod["SecretString"])
        self.assertEqual(dev_login["host"], "ledger-db.dev.example.com")
        self.assertEqual(prod_login["host"], "ledger-db.example.com")
        self.assertEqual(dev_login["username"], prod_login["username"])
        self.assertNotEqual(dev_login["password"], prod_login["password"])
        self.assertEqual(set(prod_login) - set(dev_login), {"sslmode"})
        self.assertEqual((dev["KmsKeyId"], prod["KmsKeyId"]), (None, "alias/ledger-key"))
        self.assertEqual((len(dev["Versions"]), len(prod["Versions"])), (2, 3))
        for secret, env in ((dev, "dev"), (prod, "prod")):
            self.assertTrue(secret["Description"])
            self.assertIn({"Key": "env", "Value": env}, secret["Tags"])
            self.assertEqual(secret["Versions"][-1]["VersionStages"], ["AWSCURRENT"])
        # The same name in two accounts is two secrets: no version id is in both.
        ids = [{version["VersionId"] for version in secret["Versions"]} for secret in (dev, prod)]
        self.assertFalse(ids[0] & ids[1])
        with self.second_account():
            self.assertEqual(json.loads(self.sm("GetSecretValue", SecretId="ledger/db")["SecretString"]), prod_login)
        self.assertEqual(json.loads(self.sm("GetSecretValue", SecretId="ledger/db")["SecretString"]), dev_login)

    def test_a_write_in_one_account_leaves_the_other_alone(self):
        before = self.value("/ledger/env")
        with self.second_account():
            answer = self.ssm("PutParameter", Name="/ledger/env", Value="APP_ENV=prod", Overwrite=True)
            self.assertEqual(answer["Version"], 4)
            newest = self.history("/ledger/env")[-1]
            # You are another caller there, and the version says so.
            self.assertEqual(
                newest["LastModifiedUser"], f"arn:aws:sts::{SECOND_ACCOUNT}:assumed-role/DemoAdmin/demo.user"
            )
            self.ssm("PutParameter", Name="/ledger/only-prod", Value="1", Type="String")
            self.sm("PutSecretValue", SecretId="ledger/db", SecretString="demo-only-new")
            self.sm("CreateSecret", Name="ledger/only-prod", SecretString="demo-only-x")
            self.assertEqual(self.ssm("DeleteParameter", Name="/ledger/api-token"), {})
        self.assertEqual(self.value("/ledger/env"), before)
        self.assertEqual(len(self.history("/ledger/env")), 3)
        self.assertEqual(self.value("/ledger/api-token"), "demo-only-token-ledger-dev-2")
        self.ssm_refuses("ParameterNotFound", "GetParameter", Name="/ledger/only-prod")
        self.sm_refuses("ResourceNotFoundException", "DescribeSecret", SecretId="ledger/only-prod")
        self.assertEqual(self.version_count("ledger/db"), 2)
        # And the other way round.
        self.ssm("PutParameter", Name="/ledger/only-dev", Value="1", Type="String")
        self.assertEqual(self.history("/ledger/only-dev")[0]["LastModifiedUser"], CALLER)
        self.ssm("DeleteParameter", Name="/ledger/feature-flags")
        with self.second_account():
            self.ssm_refuses("ParameterNotFound", "GetParameter", Name="/ledger/only-dev")
            self.assertEqual(self.metadata("/ledger/feature-flags")["Version"], 2)
            self.assertEqual(self.version_count("ledger/db"), 4)

    def test_a_denied_item_names_the_caller_of_its_account(self):
        with self.second_account():
            why = self.ssm_refuses(
                "AccessDeniedException", "PutParameter", Name="/ledger/denied", Value="1", Type="String"
            )
        self.assertIn(f"arn:aws:sts::{SECOND_ACCOUNT}:assumed-role/DemoAdmin/demo.user", why)
        self.assertIn(f"arn:aws:ssm:us-east-1:{SECOND_ACCOUNT}:parameter/ledger/denied", why)

    def test_the_control_address_changes_the_account_that_it_names(self):
        answer = self.control(action="change", account="second", kind="parameter", name="/ledger/env", value="A=1")
        self.assertEqual((answer["Name"], answer["Version"]), ("/ledger/env", 4))
        with self.second_account():
            newest = self.history("/ledger/env")[-1]
        self.assertEqual(newest["Value"], "A=1")
        # A colleague of that account saved it.
        self.assertRegex(
            newest["LastModifiedUser"],
            rf"^arn:aws:sts::{SECOND_ACCOUNT}:assumed-role/AWSReservedSSO_[A-Za-z0-9_]+/[a-z.]+@example\.com$",
        )
        self.assertEqual(len(self.history("/ledger/env")), 3)
        self.control(action="change", account="second", kind="secret", name="ledger/db", value="demo-only-9")
        self.assertEqual(self.state(account="second")["secrets"]["ledger/db"]["SecretString"], "demo-only-9")
        self.assertNotEqual(self.state()["secrets"]["ledger/db"]["SecretString"], "demo-only-9")
        # Without an account, and with "first", it is the first account, as before.
        self.control(action="change", kind="parameter", name="/ledger/env", value="B=1")
        self.control(action="change", account="first", kind="parameter", name="/ledger/env", value="B=2")
        history = self.history("/ledger/env")
        self.assertEqual([entry["Value"] for entry in history[-2:]], ["B=1", "B=2"])
        self.assertEqual(history[-1]["LastModifiedUser"], MAYA)
        self.assertEqual(self.state(account="second")["parameters"]["/ledger/env"]["Version"], 4)
        self.assertEqual(self.state(account="first"), self.state())

    def test_the_control_address_refuses_an_account_that_it_does_not_know(self):
        for account in ("third", "", 2, None, SECOND_ACCOUNT):
            self.assertIn('"first" or "second"', self.control_refuses(action="state", account=account))
            why = self.control_refuses(
                action="change", account=account, kind="parameter", name="/ledger/env", value="A=1"
            )
            self.assertIn('"first" or "second"', why)
        for account in ("first", "second"):
            self.assertEqual(self.state(account=account)["parameters"]["/ledger/env"]["Version"], 3)

    def test_the_switches_hold_for_both_accounts(self):
        with self.second_account():
            self.ssm("DescribeParameters")
            self.who_am_i()
        self.ssm("DescribeParameters")
        # The calls of both accounts are counted together.
        for account in ("first", "second"):
            self.assertEqual(
                self.state(account=account)["calls"], {"DescribeParameters": 2, "GetCallerIdentity": 1}
            )
        self.control(action="expire")
        self.assertTrue(self.state(account="second")["expired"])
        with self.second_account():
            self.ssm_refuses("ExpiredTokenException", "DescribeParameters")
            self.assertEqual(self.who_am_i()[0], 403)
        self.control(action="renew")
        with self.second_account():
            self.assertEqual(len(self.ssm("DescribeParameters")["Parameters"]), 3)

    def test_a_request_line_says_when_it_went_to_the_second_account(self):
        self.ssm("GetParameter", Name="/ledger/env")
        with self.second_account():
            self.ssm("GetParameter", Name="/ledger/env")
            self.sm("GetSecretValue", SecretId="ledger/db")
            self.who_am_i()
            self.post("{nope", "AmazonSSM.GetParameter")
        self.control(action="change", account="second", kind="parameter", name="/ledger/env", value="A=1")
        self.who_am_i()
        lines = self.stand_in.stop()
        self.assertEqual(
            lines,
            [
                'GetParameter {"Name": "/ledger/env"}',
                'GetParameter@second {"Name": "/ledger/env"}',
                'GetSecretValue@second {"SecretId": "ledger/db"}',
                'GetCallerIdentity@second {"Action": "GetCallerIdentity", "Version": "2011-06-15"}',
                'GetParameter@second "{nope"',
                '__control {"action": "change", "account": "second", "kind": "parameter", '
                '"name": "/ledger/env", "value": "A=1"}',
                'GetCallerIdentity {"Action": "GetCallerIdentity", "Version": "2011-06-15"}',
            ],
        )
        for line in lines:
            json.loads(line.partition(" ")[2])


class TwoAccountsDeniedTest(StandInTest):
    """The second account also keeps an item with `denied` in its name from you."""

    def test_any_name_with_denied_in_it_is_refused_in_the_second_account(self):
        self.control(action="change", account="second", kind="parameter", name="/ledger/denied", value="1")
        with self.second_account():
            self.assertIn("/ledger/denied", [found["Name"] for found in self.described()])
            self.ssm_refuses("AccessDeniedException", "GetParameter", Name="/ledger/denied")
        self.ssm_refuses("ParameterNotFound", "GetParameter", Name="/ledger/not-there")


class DeniedTest(StandInTest):
    """--with-denied adds items that answer AccessDeniedException."""

    options = ("--with-denied",)
    PARAMETER = "/prod/shop/denied-by-policy"
    SECRET = "prod/shop/denied-by-policy"

    def test_the_switch_adds_one_parameter_and_one_secret(self):
        names = [found["Name"] for found in self.described(MaxResults=50)]
        self.assertEqual([name for name in names if "denied" in name], [self.PARAMETER])
        self.assertEqual(len(names), 30)
        secrets = self.secret_names()
        self.assertEqual([name for name in secrets if "denied" in name], [self.SECRET])
        self.assertEqual(len(secrets), 9)
        # The second account gets none of the two.
        with self.second_account():
            self.assertEqual([found["Name"] for found in self.described(MaxResults=50)], list(LEDGER))
            self.assertEqual(self.secret_names(), ["ledger/db"])

    def test_the_parameter_is_listed_and_not_readable(self):
        self.assertEqual(self.metadata(self.PARAMETER)["Type"], "SecureString")
        for decrypt in (True, False):
            message = self.ssm_refuses(
                "AccessDeniedException", "GetParameter", Name=self.PARAMETER, WithDecryption=decrypt
            )
            self.assertIn("is not authorized to perform: ssm:GetParameter on resource", message)
            self.assertIn(self.PARAMETER.lstrip("/"), message)
        # Its history holds the old values, so that is refused as well.
        self.ssm_refuses("AccessDeniedException", "GetParameterHistory", Name=self.PARAMETER)

    def test_get_parameters_fails_as_a_whole(self):
        status, answer = self.call(
            "AmazonSSM.GetParameters", Names=["/dev/shop/env", self.PARAMETER, "/dev/shop/api-token"]
        )
        self.assertEqual((status, answer["__type"]), (400, "AccessDeniedException"))
        self.assertNotIn("Parameters", answer)
        self.assertEqual(len(self.ssm("GetParameters", Names=["/dev/shop/env", "/qa/shop/env"])["Parameters"]), 2)

    def test_the_parameter_can_not_be_written(self):
        before = self.state()["parameters"][self.PARAMETER]
        write = {"Name": self.PARAMETER, "Value": "demo-only-new"}
        self.ssm_refuses("AccessDeniedException", "PutParameter", Overwrite=True, **write)
        self.ssm_refuses("AccessDeniedException", "PutParameter", Type="SecureString", **write)
        self.ssm_refuses("AccessDeniedException", "DeleteParameter", Name=self.PARAMETER)
        self.assertEqual(self.state()["parameters"][self.PARAMETER], before)

    def test_the_secret_is_listed_and_not_readable_or_writable(self):
        self.assertEqual(self.sm("DescribeSecret", SecretId=self.SECRET)["Name"], self.SECRET)
        self.assertEqual(self.version_count(self.SECRET), 1)
        before = self.state()["secrets"][self.SECRET]
        refused = (
            ("GetSecretValue", {}),
            ("PutSecretValue", {"SecretString": "demo-only-new"}),
            ("UpdateSecret", {"Description": "x"}),
            ("DeleteSecret", {}),
            ("DeleteSecret", {"ForceDeleteWithoutRecovery": True}),
            ("RestoreSecret", {}),
            ("TagResource", {"Tags": [{"Key": "a", "Value": "b"}]}),
            ("UpdateSecretVersionStage", {"VersionStage": "AWSCURRENT"}),
        )
        for operation, more in refused:
            with self.subTest(operation=operation):
                message = self.sm_refuses("AccessDeniedException", operation, SecretId=self.SECRET, **more)
                self.assertIn(f"is not authorized to perform: secretsmanager:{operation}", message)
        self.assertEqual(self.state()["secrets"][self.SECRET], before)

    def test_a_colleague_can_still_change_a_denied_item(self):
        """The control address stands for someone who has the rights that you lack."""
        self.assertEqual(
            self.control(action="change", kind="parameter", name=self.PARAMETER, value="demo-only-2")["Version"], 2
        )
        self.control(action="change", kind="secret", name=self.SECRET, value="demo-only-2")
        self.assertEqual(self.metadata(self.PARAMETER)["Version"], 2)
        self.assertEqual(self.version_count(self.SECRET), 2)
        self.ssm_refuses("AccessDeniedException", "GetParameter", Name=self.PARAMETER)


class DeniedNameTest(StandInTest):
    """The rule is in the name, so a test can make its own denied item."""

    def test_without_the_switch_no_item_is_denied(self):
        self.assertFalse([name for name in self.state()["parameters"] if "denied" in name.lower()])
        self.assertFalse([name for name in self.state()["secrets"] if "denied" in name.lower()])

    def test_any_name_with_denied_in_it_is_refused(self):
        self.ssm_refuses(
            "AccessDeniedException", "PutParameter", Name="/dev/shop/Denied-too", Value="1", Type="String"
        )
        self.sm_refuses("AccessDeniedException", "CreateSecret", Name="dev/shop/denied-too", SecretString="x")
        # A colleague can make one, and then it is listed and not readable.
        self.control(action="change", kind="parameter", name="/dev/shop/denied-too", value="1")
        self.assertEqual(self.metadata("/dev/shop/denied-too")["Version"], 1)
        self.ssm_refuses("AccessDeniedException", "GetParameter", Name="/dev/shop/denied-too")
        self.ssm_refuses("AccessDeniedException", "GetParameters", Names=["/dev/shop/denied-too"])


class ThrottleTest(StandInTest):
    """--throttle N refuses the first N GetParameters calls."""

    options = ("--throttle", "3")

    def test_the_first_calls_are_refused_and_the_next_ones_answered(self):
        self.assertEqual(self.state()["throttle"], 3)
        # Only GetParameters is throttled, and other calls do not use up the count.
        self.ssm("DescribeParameters")
        self.ssm("GetParameter", Name="/dev/shop/env")
        for _ in range(3):
            status, answer = self.call("AmazonSSM.GetParameters", Names=["/dev/shop/env"])
            self.assertEqual(status, 400)
            self.assertEqual(answer, {"__type": "ThrottlingException", "message": "Rate exceeded"})
        self.assertEqual(self.state()["throttle"], 0)
        for _ in range(2):
            answer = self.ssm("GetParameters", Names=["/dev/shop/env"])
            self.assertEqual(len(answer["Parameters"]), 1)


class ControlTest(StandInTest):
    """The control address: what a test uses to set a scene."""

    def test_change_writes_a_parameter_version_as_a_colleague(self):
        leo = f"arn:aws:iam::{ACCOUNT}:user/leo"
        answer = self.control(
            action="change", kind="parameter", name="/dev/shop/env", value="X=changed", user=leo
        )
        self.assertEqual((answer["Name"], answer["Version"]), ("/dev/shop/env", 7))
        latest = self.metadata("/dev/shop/env")
        self.assertEqual((latest["Version"], latest["LastModifiedUser"]), (7, leo))
        self.assertAlmostEqual(latest["LastModifiedDate"], time.time(), delta=60)
        self.assertEqual(self.value("/dev/shop/env"), "X=changed")
        self.assertEqual(len(self.history("/dev/shop/env")), 7)

    def test_change_without_a_user_names_a_made_up_colleague(self):
        self.control(action="change", kind="parameter", name="/dev/shop/env", value="X=changed")
        self.assertEqual(self.metadata("/dev/shop/env")["LastModifiedUser"], MAYA)

    def test_change_keeps_what_the_parameter_is(self):
        """A careful colleague keeps the type, the key, the tier and the description."""
        before = self.metadata("/dev/shop/api-token")
        self.control(action="change", kind="parameter", name="/dev/shop/api-token", value="demo-only-token-dev-3")
        after = self.metadata("/dev/shop/api-token")
        for kept in ("Type", "KeyId", "Tier", "DataType", "Description"):
            self.assertEqual(after[kept], before[kept])
        self.assertEqual((after["KeyId"], after["Version"]), ("alias/shop-key", 4))
        self.control(action="change", kind="parameter", name="/dev/shop/feature-flags", value='{"a": 1}')
        flags = self.metadata("/dev/shop/feature-flags")
        self.assertEqual((flags["DataType"], flags["Tier"]), ("json", "Advanced"))

    def test_change_can_set_more_than_the_value(self):
        self.control(
            action="change",
            kind="parameter",
            name="/dev/shop/api-token",
            value="demo-only-token-dev-3",
            key_id="alias/other-key",
            description="Changed by a colleague",
        )
        after = self.metadata("/dev/shop/api-token")
        self.assertEqual(
            (after["KeyId"], after["Description"]), ("alias/other-key", "Changed by a colleague")
        )
        self.control(
            action="change", kind="parameter", name="/dev/shop/env", value="1", type="StringList", tier="Advanced"
        )
        after = self.metadata("/dev/shop/env")
        self.assertEqual((after["Type"], after["Tier"]), ("StringList", "Advanced"))
        self.control(action="change", kind="parameter", name="/dev/billing/max-retries", value="x", data_type="text")
        self.assertEqual(self.metadata("/dev/billing/max-retries")["DataType"], "text")

    def test_change_follows_the_rules_of_put_parameter(self):
        why = self.control_refuses(action="change", kind="parameter", name="/dev/billing/max-retries", value="many")
        self.assertIn("not a valid integer", why)
        self.assertEqual(self.metadata("/dev/billing/max-retries")["Version"], 1)

    def test_change_makes_a_parameter_that_is_not_there(self):
        answer = self.control(action="change", kind="parameter", name="/dev/shop/new", value="1")
        self.assertEqual(answer["Version"], 1)
        self.assertEqual(self.metadata("/dev/shop/new")["Type"], "String")

    def test_change_writes_a_secret_version(self):
        name = "dev/shop/db"
        was_current = version_with(self.stages(name), "AWSCURRENT")
        answer = self.control(action="change", kind="secret", name=name, value="demo-only-changed")
        self.assertEqual(answer["Name"], name)
        self.assertEqual(self.stages(name), {answer["VersionId"]: ["AWSCURRENT"], was_current: ["AWSPREVIOUS"]})
        self.assertEqual(self.sm("GetSecretValue", SecretId=name)["SecretString"], "demo-only-changed")
        self.assertEqual(self.version_count(name), 4)
        self.assertAlmostEqual(self.sm("DescribeSecret", SecretId=name)["LastChangedDate"], time.time(), delta=60)

    def test_change_makes_a_secret_that_is_not_there(self):
        self.control(action="change", kind="secret", name="dev/shop/new", value="demo-only-new")
        self.assertEqual(self.sm("GetSecretValue", SecretId="dev/shop/new")["SecretString"], "demo-only-new")

    def test_change_refuses_a_request_that_misses_something(self):
        for request in (
            {"kind": "parameter", "name": "/dev/shop/env"},
            {"kind": "parameter", "value": "1"},
            {"kind": "file", "name": "/dev/shop/env", "value": "1"},
            {"name": "/dev/shop/env", "value": "1"},
            {"kind": "secret", "name": "dev/shop/db", "value": ""},
        ):
            with self.subTest(request=request):
                self.control_refuses(action="change", **request)
        self.assertEqual(self.metadata("/dev/shop/env")["Version"], 6)

    def test_expire_makes_every_aws_call_fail_until_renew(self):
        self.assertEqual(self.control(action="expire")["expired"], True)
        for _ in range(2):
            status, answer = self.call("AmazonSSM.DescribeParameters")
            self.assertEqual((status, answer["__type"]), (400, "ExpiredTokenException"))
            self.assertIn("expired", message_of(answer))
        self.ssm_refuses("ExpiredTokenException", "PutParameter", Name="/dev/shop/env", Value="1", Overwrite=True)
        self.sm_refuses("ExpiredTokenException", "ListSecrets")
        # STS has its own name for this error, and its own status.
        status, root = self.who_am_i()
        self.assertEqual((status, local_name(root)), (403, "ErrorResponse"))
        self.assertEqual({local_name(field): field.text for field in root[0]}["Code"], "ExpiredToken")
        # The control address still answers, and nothing was written.
        state = self.state()
        self.assertTrue(state["expired"])
        self.assertEqual(state["parameters"]["/dev/shop/env"]["Version"], 6)

        self.assertEqual(self.control(action="renew")["expired"], False)
        self.ssm("DescribeParameters")
        self.sm("ListSecrets")
        self.assertEqual(self.who_am_i()[0], 200)

    def test_delay_makes_every_aws_call_wait(self):
        self.assertEqual(self.control(action="delay", seconds=0.4)["delay"], 0.4)
        started = time.monotonic()
        self.ssm("DescribeParameters")
        self.assertGreaterEqual(time.monotonic() - started, 0.4)
        # The control address itself does not wait.
        self.control(action="delay", seconds=30)
        started = time.monotonic()
        self.assertEqual(self.state()["delay"], 30)
        self.control(action="delay", seconds=0)
        self.ssm("DescribeParameters")
        self.assertLess(time.monotonic() - started, 15)

    def test_delay_refuses_what_is_not_a_time(self):
        for seconds in (-1, "2", None, True):
            with self.subTest(seconds=seconds):
                self.control_refuses(action="delay", seconds=seconds)
        self.assertEqual(self.state()["delay"], 0)

    def test_state_gives_all_that_is_stored(self):
        self.ssm("DescribeParameters")
        self.ssm("DescribeParameters")
        self.sm("GetSecretValue", SecretId="dev/shop/db")
        self.who_am_i()
        state = self.state()
        self.assertEqual(
            set(state),
            {"ok", "account", "parameters", "secrets", "expired", "delay", "throttle", "calls"},
        )
        self.assertEqual(state["account"], ACCOUNT)
        self.assertEqual((state["expired"], state["delay"], state["throttle"]), (False, 0, 0))
        self.assertEqual(
            state["calls"], {"DescribeParameters": 2, "GetSecretValue": 1, "GetCallerIdentity": 1}
        )
        self.assertEqual(len(state["parameters"]), 29)
        env = state["parameters"]["/dev/shop/env"]
        self.assertEqual((env["Version"], env["Type"], env["Tier"], env["DataType"]), (6, "String", "Standard", "text"))
        self.assertEqual(env["Value"], self.value("/dev/shop/env"))
        self.assertEqual([version["Version"] for version in env["History"]], [1, 2, 3, 4, 5, 6])
        self.assertEqual(state["parameters"]["/dev/shop/api-token"]["Value"], "demo-only-token-dev-2")
        self.assertEqual(len(state["secrets"]), 9)
        login = state["secrets"]["dev/shop/db"]
        self.assertEqual(json.loads(login["SecretString"])["password"], "demo-only-password-3")
        self.assertEqual(len(login["Versions"]), 3)
        self.assertEqual(login["Versions"][-1]["VersionStages"], ["AWSCURRENT"])
        # Bytes are shown as base64.
        binary = state["secrets"]["prod/billing/license-file"]
        self.assertIsNone(binary["SecretString"])
        self.assertIn(b"made-up", base64.b64decode(binary["SecretBinary"], validate=True))

    def test_a_request_that_is_not_understood_is_refused(self):
        why = self.control_refuses(action="explode")
        for action in ("change", "expire", "renew", "delay", "state"):
            self.assertIn(action, why)
        self.control_refuses()
        for body in ("not json", "[1, 2]", ""):
            status, _, text = self.post(body, path="/__control")
            self.assertEqual((status, json.loads(text)["ok"]), (400, False))


class DelayOptionTest(StandInTest):
    """--delay waits before every answer."""

    options = ("--delay", "0.3")

    def test_every_aws_call_waits(self):
        self.assertEqual(self.state()["delay"], 0.3)
        for send in (
            lambda: self.ssm("DescribeParameters"),
            lambda: self.sm("ListSecrets"),
            self.who_am_i,
        ):
            started = time.monotonic()
            send()
            self.assertGreaterEqual(time.monotonic() - started, 0.3)


class RequestLinesTest(StandInTest):
    """The stand-in prints one line for each request: the operation and the request."""

    def test_one_line_for_each_request(self):
        self.ssm("DescribeParameters", MaxResults=5)
        self.ssm("PutParameter", Name="/t/menu", Value="crème brûlée", Type="String")
        self.sm("GetSecretValue", SecretId="dev/shop/db")
        self.sm_refuses("ResourceNotFoundException", "GetSecretValue", SecretId="nope")
        self.who_am_i()
        self.state()
        lines = self.stand_in.stop()
        self.assertEqual(
            lines,
            [
                'DescribeParameters {"MaxResults": 5}',
                r'PutParameter {"Name": "/t/menu", "Value": "cr\u00e8me br\u00fbl\u00e9e", "Type": "String"}',
                'GetSecretValue {"SecretId": "dev/shop/db"}',
                'GetSecretValue {"SecretId": "nope"}',
                'GetCallerIdentity {"Action": "GetCallerIdentity", "Version": "2011-06-15"}',
                '__control {"action": "state"}',
            ],
        )
        # What follows the operation is JSON, also for a request that has none.
        for line in lines:
            json.loads(line.partition(" ")[2])

    def test_a_request_that_is_not_json_is_refused_and_still_printed(self):
        status, _, text = self.post("{nope", "AmazonSSM.GetParameter")
        self.assertEqual((status, json.loads(text)["__type"]), (400, "SerializationException"))
        self.assertEqual(self.stand_in.stop(), ['GetParameter "{nope"'])


class QuietTest(StandInTest):
    """--quiet prints no line for a request."""

    options = ("--quiet",)

    def test_no_request_lines(self):
        self.ssm("DescribeParameters")
        self.sm("ListSecrets")
        self.who_am_i()
        self.state()
        self.assertEqual(self.stand_in.stop(), [])


class ProgramTest(StandInTest):
    """How the stand-in behaves as a program and as a web server."""

    def run_script(self, *options):
        return subprocess.run(
            [sys.executable, str(SCRIPT), *options],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
        )

    def test_only_this_computer_can_reach_it(self):
        # It listens on 127.0.0.1 and on no other address of this computer.
        with self.assertRaises(OSError):
            socket.create_connection(("127.0.0.2", self.stand_in.port), timeout=3).close()
        # And there is no option to change that.
        refused = self.run_script("--host", "0.0.0.0", "--port", "0")
        self.assertEqual(refused.returncode, 2)
        self.assertIn("unrecognized arguments", refused.stderr)

    def test_a_request_for_another_host_name_is_refused(self):
        """A web page can't reach the stand-in through a name that points to this computer."""
        send = {"body": "{}", "target": "AmazonSSM.DescribeParameters"}
        status, _, text = self.post(headers={"Host": f"evil.example.com:{self.stand_in.port}"}, **send)
        self.assertEqual(status, 403)
        self.assertNotIn("Parameters", text)
        status, _, _ = self.post(path="/__control", body='{"action": "state"}', headers={"Host": "evil.example.com"})
        self.assertEqual(status, 403)
        for name in ("localhost", f"localhost:{self.stand_in.port}", "127.0.0.1"):
            self.assertEqual(self.post(headers={"Host": name}, **send)[0], 200)

    def test_a_request_that_a_web_page_sends_is_refused(self):
        """A browser names the page in Origin. No page may change what the stand-in holds."""
        page = {"Origin": "https://evil.example.com", "Content-Type": "text/plain"}
        status, _, _ = self.post('{"action": "expire"}', path="/__control", headers=page)
        self.assertEqual(status, 403)
        status, _, text = self.post("{}", "AmazonSSM.DescribeParameters", headers=page)
        self.assertEqual(status, 403)
        self.assertNotIn("Parameters", text)
        self.assertFalse(self.state()["expired"])
        # The refused requests are not printed, and not counted.
        self.assertEqual(self.state()["calls"], {})

    def test_a_request_that_is_too_large_is_refused(self):
        connection = http.client.HTTPConnection("127.0.0.1", self.stand_in.port, timeout=20)
        self.addCleanup(connection.close)
        headers = {"Content-Type": JSON_TYPE, "X-Amz-Target": "AmazonSSM.PutParameter"}
        connection.request("POST", "/", body=b"x" * (1024 * 1024 + 1), headers=headers)
        response = connection.getresponse()
        self.assertEqual(response.status, 413)
        response.read()
        # The connection is still good for the next request.
        connection.request("POST", "/", body=b"x" * (1024 * 1024), headers=headers)
        response = connection.getresponse()
        self.assertEqual((response.status, json.loads(response.read())["__type"]), (400, "SerializationException"))
        self.assertEqual(self.stand_in.stop(), ['PutParameter "' + "x" * (1024 * 1024) + '"'])

    def test_a_port_that_is_taken_gives_a_short_message(self):
        second = self.run_script("--port", str(self.stand_in.port))
        self.assertEqual(second.returncode, 1)
        self.assertIn(f"Could not listen on 127.0.0.1:{self.stand_in.port}", second.stderr)
        self.assertNotIn("Traceback", second.stderr)
        self.assertEqual(self.run_script("--port", "70000").returncode, 1)
        self.assertEqual(self.run_script("--port", "-1").returncode, 2)

    def test_help_names_every_option(self):
        shown = self.run_script("--help")
        self.assertEqual(shown.returncode, 0)
        for option in ("--port", "--delay", "--with-denied", "--throttle", "--quiet"):
            self.assertIn(option, shown.stdout)

    def test_options_that_are_not_numbers_are_refused(self):
        for options in (("--delay", "-1"), ("--delay", "soon"), ("--throttle", "-1"), ("--throttle", "1.5")):
            with self.subTest(options=options):
                self.assertEqual(self.run_script("--port", "0", *options).returncode, 2)

    def test_several_requests_on_one_connection(self):
        """The AWS SDK keeps its connection open between calls."""
        connection = http.client.HTTPConnection("127.0.0.1", self.stand_in.port, timeout=20)
        self.addCleanup(connection.close)
        for _ in range(3):
            headers = {"Content-Type": JSON_TYPE, "X-Amz-Target": "AmazonSSM.DescribeParameters"}
            connection.request("POST", "/", body=b"{}", headers=headers)
            response = connection.getresponse()
            self.assertEqual(response.status, 200)
            self.assertEqual(response.headers["Content-Type"], JSON_TYPE)
            self.assertTrue(response.headers["x-amzn-RequestId"])
            self.assertEqual(len(json.loads(response.read())["Parameters"]), 10)

    def test_an_error_is_json_with_the_code_in_type(self):
        status, headers, text = self.post('{"Name": "/nope"}', "AmazonSSM.GetParameter")
        self.assertEqual((status, headers["Content-Type"]), (400, JSON_TYPE))
        self.assertEqual(json.loads(text), {"__type": "ParameterNotFound"})

    def test_an_operation_that_the_stand_in_does_not_know_is_refused(self):
        for target in ("AmazonSSM.LabelParameterVersion", "secretsmanager.RotateSecret", "Other.GetParameter"):
            with self.subTest(target=target):
                message = self.refused("UnknownOperationException", target)
                self.assertIn(target, message)

    def test_the_region_of_the_request_is_in_the_arn(self):
        status, _, text = self.post(
            '{"Name": "/dev/shop/env"}', "AmazonSSM.GetParameter", headers=signed_by("testing", "eu-west-1")
        )
        self.assertEqual(status, 200)
        self.assertEqual(
            json.loads(text)["Parameter"]["ARN"], f"arn:aws:ssm:eu-west-1:{ACCOUNT}:parameter/dev/shop/env"
        )

    def test_a_browser_gets_a_line_that_says_what_this_is(self):
        connection = http.client.HTTPConnection("127.0.0.1", self.stand_in.port, timeout=20)
        self.addCleanup(connection.close)
        connection.request("GET", "/")
        response = connection.getresponse()
        self.assertEqual(response.status, 200)
        self.assertIn("made up", response.read().decode("utf-8"))


# What try.sh starts in these tests instead of ssm-tui. It writes down how it
# was started, asks the stand-in for the parameters of the profile that it was
# started with, and ends with status 7.
PRETEND_TUI = """#!/usr/bin/env python3
import configparser
import http.client
import json
import os
import sys

aws = {name: value for name, value in os.environ.items() if name.startswith("AWS_")}
# The profiles of the config file, as the AWS SDK reads them, and the one that was asked for.
profiles = configparser.ConfigParser()
profiles.read(aws["AWS_CONFIG_FILE"])
profiles = {section: dict(profiles[section]) for section in profiles.sections()}
asked = None
for index, word in enumerate(sys.argv):
    if word in ("--profile", "-p"):
        asked = sys.argv[index + 1]
    elif word.startswith("--profile="):
        asked = word.partition("=")[2]
    elif word.startswith("-p") and not word.startswith("--"):
        asked = word[2:]
connection = http.client.HTTPConnection("127.0.0.1", int(aws["AWS_ENDPOINT_URL"].rpartition(":")[2]), timeout=20)
headers = {"Content-Type": "application/x-amz-json-1.1", "X-Amz-Target": "AmazonSSM.DescribeParameters"}
# Like the AWS SDK: a key in the environment wins over the profile.
access_key = aws.get("AWS_ACCESS_KEY_ID") or profiles.get(f"profile {asked}", {}).get("aws_access_key_id")
if access_key:
    headers["Authorization"] = (
        f"AWS4-HMAC-SHA256 Credential={access_key}/20260101/us-east-1/ssm/aws4_request, "
        "SignedHeaders=host;x-amz-date, Signature=0000"
    )
connection.request("POST", "/", body=b'{"MaxResults": 50}', headers=headers)
parameters = json.loads(connection.getresponse().read())["Parameters"]
connection.close()
report = {
    "program": os.path.abspath(sys.argv[0]),
    "arguments": sys.argv[1:],
    "aws": aws,
    "parameters": len(parameters),
    "profiles": profiles,
    "access_key": access_key,
    "files": [name for name in ("AWS_CONFIG_FILE", "AWS_SHARED_CREDENTIALS_FILE") if os.path.exists(aws[name])],
}
with open(os.environ["PRETEND_REPORT"], "w") as out:
    json.dump(report, out)
sys.exit(7)
"""
# The AWS settings that try.sh gives to ssm-tui, besides the address and the two file names.
# No key is among them: a key in the environment would win over both profiles.
MADE_UP_SETTINGS = {
    "AWS_REGION": "us-east-1",
    "AWS_DEFAULT_REGION": "us-east-1",
    "AWS_EC2_METADATA_DISABLED": "true",
}


# The profiles that try.sh writes: one for each account of the stand-in.
MADE_UP_PROFILES = {
    "profile demo": {
        "aws_access_key_id": "testing",
        "aws_secret_access_key": "testing",
        "region": "us-east-1",
    },
    "profile demo-prod": {
        "aws_access_key_id": "second-testing",
        "aws_secret_access_key": "testing",
        "region": "us-east-1",
    },
}


def stop_group(group):
    """Stops every program in a process group. Says whether there was one to stop."""
    try:
        os.killpg(group, signal.SIGKILL)
    except ProcessLookupError:
        return False
    return True


@unittest.skipUnless(
    os.name == "posix" and shutil.which("bash") and shutil.which("python3"), "try.sh needs bash and python3"
)
class TryScriptTest(unittest.TestCase):
    """demo/try.sh starts the stand-in and then ssm-tui, and it can't reach real AWS."""

    maxDiff = None

    def setUp(self):
        self.folder = Path(tempfile.mkdtemp(prefix="try-sh-test-"))
        self.addCleanup(shutil.rmtree, self.folder, True)
        # A pretend repository, so that the test decides which ssm-tui there is.
        self.repo = self.folder / "repo"
        (self.repo / "demo").mkdir(parents=True)
        for name in ("try.sh", "mock_aws.py"):
            shutil.copy2(HERE / name, self.repo / "demo" / name)
        self.report = self.folder / "report.json"
        # Where try.sh keeps its files while it runs.
        self.scratch = self.folder / "tmp"
        self.scratch.mkdir()
        self.release = self.pretend_tui(self.repo / "target" / "release")
        if not os.access(self.release, os.X_OK):
            self.skipTest("The temporary folder does not let a program run.")

    def pretend_tui(self, folder):
        folder.mkdir(parents=True, exist_ok=True)
        program = folder / "ssm-tui"
        program.write_text(PRETEND_TUI, encoding="utf-8")
        program.chmod(0o755)
        return program

    def run_script(self, *arguments, **settings):
        """Runs try.sh. Returns how it ended and what the pretend ssm-tui wrote down.

        Every run is checked: however try.sh ends, it must stop its stand-in and
        remove its files.
        """
        environment = dict(os.environ)
        # Settings of the shell that runs the tests must not decide a test.
        for name in ("SSM_TUI_BIN", "STAND_IN_OPTIONS", "STAND_IN_LOG"):
            environment.pop(name, None)
        environment.update(PRETEND_REPORT=str(self.report), TMPDIR=str(self.scratch))
        environment.update(settings)
        if self.report.exists():
            self.report.unlink()
        # try.sh gets a process group of its own. A program that it leaves running
        # stays in that group, where it can be found and stopped.
        process = subprocess.Popen(
            [str(self.repo / "demo" / "try.sh"), *arguments],
            env=environment,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        with process:
            try:
                printed, complaints = process.communicate(timeout=120)
            except BaseException:
                stop_group(process.pid)
                raise
        # try.sh has ended, so what is in its group now was left running. It is
        # stopped at once: a failing test must not leave a stand-in behind.
        left_running = stop_group(process.pid)
        self.assertFalse(left_running, "try.sh ended, and a program that it started still ran.")
        self.assertEqual(list(self.scratch.iterdir()), [], "try.sh left files behind.")
        done = subprocess.CompletedProcess(process.args, process.returncode, printed, complaints)
        report = json.loads(self.report.read_text(encoding="utf-8")) if self.report.exists() else None
        return done, report

    def test_the_script_is_a_program(self):
        self.assertTrue(os.access(HERE / "try.sh", os.X_OK))
        self.assertEqual((HERE / "try.sh").read_text(encoding="utf-8").splitlines()[0], "#!/usr/bin/env bash")

    def test_it_starts_ssm_tui_against_the_stand_in_and_stops_the_stand_in(self):
        done, report = self.run_script("--service", "sm", "two words")
        # The status and the arguments of ssm-tui pass through.
        self.assertEqual(done.returncode, 7, done.stderr)
        # They come after the profile of the first account, which try.sh adds.
        self.assertEqual(report["arguments"], ["--profile", "demo", "--service", "sm", "two words"])
        self.assertEqual(report["program"], str(self.release))
        # The stand-in answered while ssm-tui ran.
        self.assertEqual((report["access_key"], report["parameters"]), ("testing", 29))
        self.assertRegex(report["aws"]["AWS_ENDPOINT_URL"], r"^http://127\.0\.0\.1:[0-9]+$")
        self.assertIn("Every value is made up", done.stderr)
        # That the stand-in is stopped afterwards is checked in run_script, for every run.

    def test_no_aws_setting_of_your_shell_gets_through(self):
        real_file = self.folder / "real-settings"
        real_file.write_text("[default]\nregion = eu-west-1\n", encoding="utf-8")
        yours = {
            "AWS_PROFILE": "production",
            "AWS_DEFAULT_PROFILE": "production",
            "AWS_ACCESS_KEY_ID": "a-key-of-yours",
            "AWS_SECRET_ACCESS_KEY": "a-secret-of-yours",
            "AWS_SESSION_TOKEN": "a-token-of-yours",
            "AWS_REGION": "eu-west-1",
            "AWS_CONFIG_FILE": str(real_file),
            "AWS_SHARED_CREDENTIALS_FILE": str(real_file),
            "AWS_EC2_METADATA_DISABLED": "false",
            # Each of these would send calls past AWS_ENDPOINT_URL.
            "AWS_ENDPOINT_URL": "https://ssm.example.com",
            "AWS_ENDPOINT_URL_SSM": "https://ssm.example.com",
            "AWS_ENDPOINT_URL_SECRETS_MANAGER": "https://secretsmanager.example.com",
            "AWS_ENDPOINT_URL_STS": "https://sts.example.com",
            "AWS_IGNORE_CONFIGURED_ENDPOINT_URLS": "true",
            # And these are other ways to get real keys.
            "AWS_WEB_IDENTITY_TOKEN_FILE": str(real_file),
            "AWS_ROLE_ARN": "arn:aws:iam::123456789012:role/yours",
            "AWS_CONTAINER_CREDENTIALS_FULL_URI": "http://127.0.0.1:1/keys",
        }
        done, report = self.run_script(**yours)
        self.assertEqual(done.returncode, 7, done.stderr)
        given = dict(report["aws"])
        address = given.pop("AWS_ENDPOINT_URL")
        self.assertRegex(address, r"^http://127\.0\.0\.1:[0-9]+$")
        # Two names in the folder of this run. Only the first holds a file: the two made-up profiles.
        for name in ("AWS_CONFIG_FILE", "AWS_SHARED_CREDENTIALS_FILE"):
            self.assertEqual(Path(given.pop(name)).parent.parent, self.scratch)
        self.assertEqual(report["files"], ["AWS_CONFIG_FILE"])
        self.assertEqual(report["profiles"], MADE_UP_PROFILES)
        self.assertEqual(given, MADE_UP_SETTINGS)
        for name in ("AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "AWS_PROFILE"):
            self.assertNotIn(name, given)
        self.assertEqual(report["arguments"], ["--profile", "demo"])

    def test_it_makes_a_profile_for_each_account(self):
        done, report = self.run_script()
        self.assertEqual(done.returncode, 7, done.stderr)
        self.assertEqual(report["profiles"], MADE_UP_PROFILES)
        # Nothing in the file looks like a real key.
        for profile in report["profiles"].values():
            for start in LOOKS_REAL:
                self.assertNotIn(start, json.dumps(profile))

    def test_the_profile_of_the_second_account_reaches_the_second_account(self):
        log = self.folder / "requests.log"
        for arguments in (
            ("--profile", "demo-prod"),
            ("--profile=demo-prod",),
            ("-p", "demo-prod"),
            ("-pdemo-prod",),
            ("--service", "ps", "--profile", "demo-prod", "--region", "us-east-1"),
        ):
            with self.subTest(arguments=arguments):
                done, report = self.run_script(*arguments, STAND_IN_LOG=str(log))
                self.assertEqual(done.returncode, 7, done.stderr)
                # The caller named a profile, so try.sh adds none.
                self.assertEqual(report["arguments"], list(arguments))
                self.assertEqual((report["access_key"], report["parameters"]), ("second-testing", 3))
                self.assertEqual(log.read_text(encoding="utf-8"), 'DescribeParameters@second {"MaxResults": 50}\n')

    def test_a_profile_that_the_caller_names_is_not_replaced(self):
        done, report = self.run_script("--profile", "demo")
        self.assertEqual(report["arguments"], ["--profile", "demo"])
        self.assertEqual((report["access_key"], report["parameters"]), ("testing", 29))
        # A profile of yours is not in the file, so it gets no key at all.
        done, report = self.run_script("--profile", "production")
        self.assertEqual(report["arguments"], ["--profile", "production"])
        self.assertIsNone(report["access_key"])
        self.assertNotIn("profile production", report["profiles"])

    def test_it_takes_the_release_build_then_the_debug_build_then_the_path(self):
        debug = self.pretend_tui(self.repo / "target" / "debug")
        on_path = self.pretend_tui(self.folder / "bin")
        path = f"{on_path.parent}{os.pathsep}{os.environ['PATH']}"
        # The release build is the newer one here, so there is nothing to point out.
        os.utime(debug, (1_000_000_000, 1_000_000_000))
        for expected, remove in ((self.release, self.release), (debug, debug), (on_path, None)):
            done, report = self.run_script(PATH=path)
            self.assertEqual(done.returncode, 7, done.stderr)
            self.assertEqual(report["program"], str(expected))
            self.assertIn(str(expected), done.stderr)
            self.assertNotIn("newer build", done.stderr)
            if remove:
                remove.unlink()

    def test_a_newer_debug_build_is_pointed_out(self):
        debug = self.pretend_tui(self.repo / "target" / "debug")
        os.utime(self.release, (1_000_000_000, 1_000_000_000))
        done, report = self.run_script()
        self.assertEqual(report["program"], str(self.release))
        self.assertIn("target/debug holds a newer build", done.stderr)
        self.assertIn(f"SSM_TUI_BIN={debug}", done.stderr)

    def test_without_an_ssm_tui_it_says_how_to_build_one(self):
        self.release.unlink()
        # Leave out a folder of the PATH that holds a real ssm-tui: it must not start here.
        folders = [
            folder
            for folder in os.environ["PATH"].split(os.pathsep)
            if folder and not os.path.exists(os.path.join(folder, "ssm-tui"))
        ]
        path = os.pathsep.join(folders)
        if not (shutil.which("bash", path=path) and shutil.which("python3", path=path)):
            self.skipTest("ssm-tui is installed in the same folder as bash or python3.")
        done, report = self.run_script(PATH=path)
        self.assertEqual(done.returncode, 1)
        self.assertIsNone(report)
        self.assertIn("cargo build --release", done.stderr)

    def test_ssm_tui_bin_names_the_program_to_start(self):
        other = self.pretend_tui(self.folder / "other")
        done, report = self.run_script(SSM_TUI_BIN=str(other))
        self.assertEqual(done.returncode, 7, done.stderr)
        self.assertEqual(report["program"], str(other))
        done, report = self.run_script(SSM_TUI_BIN=str(self.folder / "missing"))
        self.assertEqual(done.returncode, 1)
        self.assertIsNone(report)
        self.assertIn("is not a program", done.stderr)

    def test_stand_in_options_go_to_the_stand_in(self):
        done, report = self.run_script(STAND_IN_OPTIONS="--with-denied --delay 0")
        self.assertEqual(done.returncode, 7, done.stderr)
        self.assertEqual(report["parameters"], 30)

    def test_stand_in_options_can_name_the_port(self):
        """So that you know where the control address is while ssm-tui runs."""
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        done, report = self.run_script(STAND_IN_OPTIONS=f"--port {port}")
        self.assertEqual(done.returncode, 7, done.stderr)
        self.assertEqual(report["aws"]["AWS_ENDPOINT_URL"], f"http://127.0.0.1:{port}")

    def test_stand_in_log_gets_a_line_for_each_request(self):
        log = self.folder / "requests.log"
        done, _ = self.run_script(STAND_IN_LOG=str(log))
        self.assertEqual(done.returncode, 7, done.stderr)
        self.assertEqual(log.read_text(encoding="utf-8"), 'DescribeParameters {"MaxResults": 50}\n')

    def test_a_stand_in_that_does_not_start_is_reported(self):
        done, report = self.run_script(STAND_IN_OPTIONS="--no-such-option")
        self.assertEqual(done.returncode, 1)
        # ssm-tui was not started.
        self.assertIsNone(report)
        self.assertIn("the stand-in did not start", done.stderr)
        self.assertIn("--no-such-option", done.stderr)


if __name__ == "__main__":
    unittest.main()
