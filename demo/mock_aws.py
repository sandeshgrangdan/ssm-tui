#!/usr/bin/env python3
"""A local stand-in for AWS, with made-up data, for ssm-tui.

It answers the calls that ssm-tui makes to Parameter Store, Secrets Manager
and STS (Security Token Service), from data that it keeps in memory. Every
host, name, password and token here is invented. The stand-in never talks to
AWS, and it only listens on this computer (127.0.0.1).

Use it to try ssm-tui without an AWS account, to test it by hand, and to
record a demo that shows no real secret:

    python3 demo/mock_aws.py --port 5201 [--delay 0.3] [--with-denied]
                             [--throttle N] [--quiet]

It prints one line for each request: the operation, then the request as JSON.
demo/README.md describes the options and the control address for tests.

The stand-in plays two AWS accounts. A request that is signed with an access
key id that starts with `second` goes to the second account, 210987654321.
Every other request goes to the first account, 123456789012.

The error codes are the ones AWS uses. The wording of a message follows AWS
where it is known. Elsewhere it is the stand-in's own.
"""

import argparse
import base64
import copy
import hashlib
import ipaddress
import json
import re
import string
import sys
import threading
import time
import traceback
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit
from xml.sax.saxutils import escape

# Never another address: the stand-in must not be reachable from another computer.
HOST = "127.0.0.1"
# The stand-in plays two AWS accounts. A request goes to the second account when
# the access key id that it is signed with starts with this word, for example
# `second-testing`. Every other request goes to the first account.
ACCOUNT = "123456789012"
SECOND_ACCOUNT = "210987654321"
SECOND_KEY_START = "second"
DEFAULT_REGION = "us-east-1"


def caller_arn(account):
    """Who the stand-in says you are in an account. Parameters that you save carry this name."""
    return f"arn:aws:sts::{account}:assumed-role/DemoAdmin/demo.user"


CALLER_ARN = caller_arn(ACCOUNT)
CALLER_USER_ID = "AROADEMOSTANDINEXAMPLE:demo.user"

# The key of a SecureString that is written without a key.
DEFAULT_KEY = "alias/aws/ssm"

EXPIRED = "The security token included in the request is expired"
MINUTE, HOUR, DAY = 60, 3600, 86400
MAX_BODY = 1024 * 1024

ABOUT = (
    "This is a local stand-in for AWS, for ssm-tui. All its data is made up.\n"
    "See demo/README.md in the ssm-tui repository.\n"
)


class AwsError(Exception):
    """An error answer, as AWS gives it."""

    def __init__(self, code, message=None, key="message", status=400):
        super().__init__(f"{code}: {message}" if message else code)
        self.code = code
        self.message = message
        # Some AWS errors spell it `message`, others `Message`.
        self.key = key
        self.status = status

    def body(self):
        body = {"__type": self.code}
        if self.message is not None:
            body[self.key] = self.message
        return body


def invalid(message):
    """The answer to a request that breaks a rule."""
    return AwsError("ValidationException", message)


def secrets_error(code, message):
    """An error of Secrets Manager, which spells it `Message`."""
    return AwsError(code, message, key="Message")


# --- Data types of a parameter ---

ANY_TYPE = ("String", "StringList", "SecureString")
ONE_VALUE = ("String", "SecureString")

# Each data type, with the parameter types that AWS allows it with.
DATA_TYPES = {
    "text": ANY_TYPE,
    "aws:ec2:image": ("String",),
    "aws:region": ONE_VALUE,
    "aws:account:id": ANY_TYPE,
    "boolean": ONE_VALUE,
    "integer": ONE_VALUE,
    "float": ONE_VALUE,
    "binary": ONE_VALUE,
    "hostname": ONE_VALUE,
    "email": ANY_TYPE,
    "ipv4-address": ANY_TYPE,
    "ipv6-address": ANY_TYPE,
    "url": ONE_VALUE,
    "json": ONE_VALUE,
    "jsonc": ONE_VALUE,
}
# These need an Advanced parameter.
ADVANCED_ONLY = ("url", "json", "jsonc")
STANDARD_BYTES, ADVANCED_BYTES = 4096, 8192
PARAMETER_TYPES = ("String", "StringList", "SecureString")
TIERS = ("Standard", "Advanced", "Intelligent-Tiering")


def _integer(value):
    if not re.fullmatch(r"-?(0|[1-9][0-9]*)", value):
        return (
            "A value must be an optional minus sign followed by digits, with no leading "
            "zeros, no plus sign, no decimal point and no whitespace."
        )
    if not -(2**31) <= int(value) < 2**31:
        return "It is outside the supported integer range."
    return None


def _boolean(value):
    if value in ("true", "True", "TRUE", "false", "False", "FALSE", "0", "1"):
        return None
    return "Valid values are true, True, TRUE, false, False, FALSE, 0 and 1."


def _float(value):
    if not re.fullmatch(r"[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?", value):
        return "It must be a number, such as 3.14, -0.5 or 1e5."
    number = float(value)
    digits = re.split("[eE]", value)[0]
    # Too large becomes infinity, too small becomes zero: AWS refuses both.
    if number in (float("inf"), float("-inf")) or (number == 0 and re.search("[1-9]", digits)):
        return "It does not fit in a 64-bit floating-point number."
    return None


def _binary(value):
    return None if re.fullmatch("[01]+", value) else "It can contain only the digits 0 and 1."


def _account_id(value):
    return None if re.fullmatch("[0-9]{12}", value) else "It must be 12 digits."


def _region(value):
    # Only the form is checked. AWS also checks that the Region exists.
    if re.fullmatch(r"[a-z]{2,4}(-[a-z]+)+-[0-9]{1,2}", value):
        return None
    return "It must be the name of an AWS Region, such as us-east-1."


def _image(value):
    # AWS checks an image later, in the background, and also that it exists.
    # The stand-in checks the form only, and at once.
    if re.fullmatch(r"ami-([0-9a-f]{8}|[0-9a-f]{17})", value):
        return None
    return "It must look like ami-0123456789abcdef0."


def _ipv4(value):
    parts = value.split(".")
    if len(parts) == 4 and all(
        re.fullmatch("0|[1-9][0-9]{0,2}", part) and int(part) <= 255 for part in parts
    ):
        return None
    return "It must be one address, such as 192.0.2.1, with no leading zeros, prefix or port."


def _ipv6(value):
    problem = "It must be one address, such as 2001:db8::1, with no prefix, port, zone or brackets."
    if any(sign in value for sign in "%[]/"):
        return problem
    try:
        ipaddress.IPv6Address(value)
    except ValueError:
        return problem
    return None


def _hostname(value):
    if not value.isascii():
        return "Give an internationalized name in punycode (xn--)."
    if "_" in value:
        return "It contains an underscore."
    if _ipv4(value) is None:
        return "It is an IP address."
    label = r"[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?"
    if len(value) > 253 or not re.fullmatch(rf"{label}(\.{label})*", value):
        return "Each part can contain letters, digits and hyphens, and can't start or end with a hyphen."
    return None


def _email(value):
    if re.search(r"[\s\x00-\x1f\x7f]", value):
        return "It contains whitespace or a control character."
    if "@" not in value:
        return "It has no @."
    local, _, domain = value.rpartition("@")
    if not local or "@" in local or any(sign in value for sign in '<>"'):
        return "It must be a bare address, such as mary_major@example.com."
    if "." not in domain or _hostname(domain):
        return "Its domain must have at least two parts, such as example.com."
    return None


def _url(value):
    if re.search(r"\s", value):
        return "It contains whitespace."
    if not re.match(r"[A-Za-z][A-Za-z0-9+.-]*://", value):
        return "It must start with a scheme followed by ://"
    try:
        parts = urlsplit(value)
        host, password = parts.hostname, parts.password
    except ValueError:
        return "Its host is not valid."
    if not host:
        return "It has no host."
    if password is not None:
        return "It contains a password. Store secrets in AWS Secrets Manager."
    return None


def _unique_keys(pairs):
    keys = [key for key, _ in pairs]
    for key in keys:
        if keys.count(key) > 1:
            raise ValueError(f"It has a duplicate object key: {key}")
    return dict(pairs)


def _no_constant(name):
    raise ValueError(f"{name} is not JSON")


def _depth(value):
    """How deep the objects and arrays of a JSON value are nested."""
    deepest, todo = 0, [(value, 1)]
    while todo:
        item, depth = todo.pop()
        if isinstance(item, (dict, list)):
            deepest = max(deepest, depth)
            children = item.values() if isinstance(item, dict) else item
            todo.extend((child, depth + 1) for child in children)
    return deepest


def _without_comments(text):
    """JSON with comments (`//` and `/* */`) as plain JSON."""
    out, index, in_string = [], 0, False
    while index < len(text):
        char = text[index]
        if in_string:
            out.append(char)
            if char == "\\" and index + 1 < len(text):
                index += 1
                out.append(text[index])
            elif char == '"':
                in_string = False
            index += 1
        elif char == '"':
            in_string = True
            out.append(char)
            index += 1
        elif text.startswith("//", index):
            end = text.find("\n", index)
            index = len(text) if end == -1 else end
        elif text.startswith("/*", index):
            end = text.find("*/", index + 2)
            if end == -1:
                raise ValueError("A block comment is not closed")
            out.append(" ")
            index = end + 2
        else:
            out.append(char)
            index += 1
    return "".join(out)


def _json(value, comments=False):
    too_deep = "It is nested deeper than 64 levels."
    try:
        text = _without_comments(value) if comments else value
        parsed = json.loads(text, object_pairs_hook=_unique_keys, parse_constant=_no_constant)
    except RecursionError:
        return too_deep
    except ValueError as err:
        return f"{err}."
    if not isinstance(parsed, (dict, list)):
        return "It must be a JSON object or array."
    if _depth(parsed) > 64:
        return too_deep
    return None


def _jsonc(value):
    return _json(value, comments=True)


# Each checked data type: how AWS names a valid value, and the check, which
# returns why a value is refused or None when it is fine.
CHECKS = {
    "aws:ec2:image": ("a valid AMI ID", _image),
    "aws:region": ("a valid AWS Region", _region),
    "aws:account:id": ("a valid AWS account ID", _account_id),
    "boolean": ("a valid boolean", _boolean),
    "integer": ("a valid integer", _integer),
    "float": ("a valid float", _float),
    "binary": ("a valid binary value", _binary),
    "hostname": ("a valid host name", _hostname),
    "email": ("a valid email address", _email),
    "ipv4-address": ("a valid IPv4 address", _ipv4),
    "ipv6-address": ("a valid IPv6 address", _ipv6),
    "url": ("a valid URL", _url),
    "json": ("valid JSON", _json),
    "jsonc": ("valid JSONC", _jsonc),
}


def value_problem(data_type, kind, value):
    """Why AWS refuses `value` for this data type, or None when it is fine.

    Every item of a StringList is checked.
    """
    if data_type not in CHECKS:
        return None
    what, check = CHECKS[data_type]
    items = value.split(",") if kind == "StringList" else [value]
    for number, item in enumerate(items, start=1):
        reason = check(item)
        if reason:
            where = f"Element {number} of the StringList: " if kind == "StringList" else ""
            return f"{where}The parameter value is not {what}. {reason}"
    return None


# --- Small helpers ---


def need(body, member):
    """A member that a request must have."""
    value = body.get(member)
    if not isinstance(value, str) or not value:
        field = member[0].lower() + member[1:]
        raise invalid(
            f"1 validation error detected: Value null at '{field}' failed to satisfy "
            "constraint: Member must not be null"
        )
    return value


def one_of(body, member, allowed):
    """A member that, when it is sent, must be one of `allowed`."""
    value = body.get(member)
    if value is not None and value not in allowed:
        field = member[0].lower() + member[1:]
        raise invalid(
            f"1 validation error detected: Value '{value}' at '{field}' failed to satisfy "
            f"constraint: Member must satisfy enum value set: [{', '.join(allowed)}]"
        )
    return value


def page_size(body, default, largest):
    size = body.get("MaxResults")
    if size is None:
        return default
    if isinstance(size, bool) or not isinstance(size, int) or not 1 <= size <= largest:
        raise invalid(
            f"1 validation error detected: Value '{size}' at 'maxResults' failed to satisfy "
            f"constraint: Member must have value between 1 and {largest}"
        )
    return size


def page_token(start):
    return base64.urlsafe_b64encode(f"stand-in page {start}".encode()).decode()


def page_start(body, error):
    """Where the page that a request asks for starts. `error` is raised for a bad token."""
    token = body.get("NextToken")
    if token is None:
        return 0
    try:
        text = base64.urlsafe_b64decode(str(token).encode()).decode()
        prefix, start = text.rsplit(" ", 1)
        start = int(start)
    except ValueError:
        raise error from None
    if prefix != "stand-in page" or start < 0:
        raise error
    return start


def parameter_arn(name, region, account=ACCOUNT):
    return f"arn:aws:ssm:{region}:{account}:parameter/{name.lstrip('/')}"


def secret_suffix(name):
    """The six characters that AWS adds to a secret's name in its ARN."""
    signs = string.ascii_letters + string.digits
    return "".join(signs[byte % len(signs)] for byte in hashlib.sha256(name.encode()).digest()[:6])


def secret_arn(name, region, account=ACCOUNT):
    return f"arn:aws:secretsmanager:{region}:{account}:secret:{name}-{secret_suffix(name)}"


def midnight(when):
    """AWS records the day on which a secret was last read, not the time."""
    return float(int(when) - int(when) % DAY)


def split_selector(reference):
    """`name:3` asks for version 3 of `name`."""
    name, _, selector = reference.partition(":")
    return name, selector or None


def hidden(name, version, account=ACCOUNT):
    """What stands for a SecureString that is read without decryption.

    It is not the value, and it does not look like real encrypted text.
    """
    # Each account encrypts with its own key, so the same name gives another text there.
    where = "" if account == ACCOUNT else f"{account}:"
    digest = hashlib.sha256(f"{where}{name}:{version['Version']}".encode()).hexdigest()[:24]
    return f"demo-ciphertext-{digest}"


NAME_RULES = 'Parameter name: can\'t be prefixed with "aws" or "ssm" (case-insensitive).'
PATH_RULES = (
    'Parameter name: can\'t be prefixed with "ssm" (case-insensitive). If formed as a path, '
    "it can consist of sub-paths divided by slash symbol; each sub-path can be formed as a "
    "mix of letters, numbers and the following 3 symbols .-_"
)


def parameter_name(text):
    """The name of a parameter to write, as Parameter Store keeps it.

    Raises the error that AWS gives for a name it refuses.
    """
    # AWS removes spaces at both ends of a name.
    name = text.strip(" ") if isinstance(text, str) else ""
    if not name:
        return need({}, "Name")
    is_path = "/" in name
    if is_path and not name.startswith("/"):
        raise invalid("Parameter name must be a fully qualified name.")
    levels = name.strip("/").split("/")
    if name == "/" or name.endswith("/") or "" in levels:
        raise invalid(PATH_RULES)
    if not re.fullmatch("[A-Za-z0-9_./-]+", name) or len(name) > 1011:
        raise invalid(
            PATH_RULES
            if is_path
            else f"{NAME_RULES} It can be formed as a mix of letters, numbers and the following "
            "3 symbols .-_"
        )
    if levels[0].lower().startswith(("aws", "ssm")):
        if is_path and levels[0].lower().startswith("aws"):
            raise AwsError(
                "AccessDeniedException",
                f"No access to reserved parameter name: {name}.",
                key="Message",
            )
        raise invalid(PATH_RULES if is_path else NAME_RULES)
    if len(levels) > 15:
        raise AwsError(
            "HierarchyLevelLimitExceededException",
            "A hierarchy can have a maximum of 15 levels.",
        )
    return name


# The filter keys of DescribeParameters that the stand-in knows, with their options.
# The first option is the one used when a filter names none.
FILTER_OPTIONS = {
    "Name": ("Equals", "BeginsWith", "Contains"),
    "Type": ("Equals", "BeginsWith"),
    "KeyId": ("Equals", "BeginsWith"),
    "Tier": ("Equals", "BeginsWith"),
    "DataType": ("Equals", "BeginsWith"),
    "Path": ("OneLevel", "Recursive"),
}
FILTER_VALUES = {"Type": PARAMETER_TYPES, "Tier": TIERS, "DataType": tuple(DATA_TYPES)}


def parameter_filters(filters):
    """Checks the ParameterFilters of a request and returns them as (key, option, values)."""
    checked = []
    for item in filters:
        key, values = item.get("Key"), item.get("Values") or []
        if key not in FILTER_OPTIONS:
            if isinstance(key, str) and (key == "Label" or key.startswith("tag:")):
                raise invalid(f"The stand-in does not support the filter key {key}.")
            raise invalid(
                f"1 validation error detected: Value '{key}' at 'parameterFilters.1.member.key' "
                "failed to satisfy constraint: Member must satisfy regular expression pattern: "
                "tag:.+|Name|Type|KeyId|Path|Label|Tier|DataType"
            )
        if any(key == other for other, _, _ in checked):
            raise AwsError(
                "InvalidFilterKey",
                f"The following filter is duplicated in the request: {key}. A request can "
                "contain only one occurrence of a specific filter.",
                key="Message",
            )
        option = item.get("Option") or FILTER_OPTIONS[key][0]
        if option not in FILTER_OPTIONS[key]:
            raise AwsError(
                "InvalidFilterOption",
                f"The following filter option is not valid: {option}. Valid options include: "
                f"[{', '.join(FILTER_OPTIONS[key])}].",
            )
        unknown = [value for value in values if value not in FILTER_VALUES.get(key, values)]
        if not values or (unknown and option == "Equals"):
            raise AwsError(
                "InvalidFilterValue",
                f"The following filter values are not valid for {key}: {', '.join(unknown)}."
                if unknown
                else f"The filter {key} needs at least one value.",
                key="Message",
            )
        checked.append((key, option, values))
    return checked


def filter_matches(key, option, values, name, latest):
    """Does one filter let this parameter through? One matching value is enough."""
    # A name is compared with one slash in front, so that `app` and `/app` are the same.
    rooted = "/" + name.lstrip("/")
    if key == "Path":
        for value in values:
            folder = value.strip("/")
            prefix = f"/{folder}/" if folder else "/"
            if rooted.startswith(prefix):
                if option == "Recursive" or "/" not in rooted[len(prefix) :]:
                    return True
        return False
    if key == "Name":
        what = rooted
        if option != "Contains":
            values = ["/" + value.lstrip("/") for value in values]
    else:
        what = latest.get(key) or ""
    if option == "Equals":
        return what in values
    if option == "BeginsWith":
        return any(what.startswith(value) for value in values)
    return any(value in what for value in values)


def secret_value(body):
    """The value in a request: text, bytes, or None when it has none."""
    text, blob = body.get("SecretString"), body.get("SecretBinary")
    if text is not None and blob is not None:
        raise secrets_error(
            "InvalidParameterException",
            "You can't specify both a binary secret value and a string secret value in the "
            "same secret.",
        )
    if blob is not None:
        try:
            return base64.b64decode(blob, validate=True)
        except (ValueError, TypeError):
            raise AwsError("SerializationException", "SecretBinary is not base64.") from None
    if text is not None and (not isinstance(text, str) or not text):
        raise invalid(
            "1 validation error detected: Value at 'secretString' failed to satisfy "
            "constraint: Member must have length greater than or equal to 1"
        )
    return text


def request_token(body):
    """The token that makes a request safe to send twice. It becomes the version id."""
    token = body.get("ClientRequestToken")
    if token is not None and not (isinstance(token, str) and 32 <= len(token) <= 64):
        raise invalid(
            f"1 validation error detected: Value '{token}' at 'clientRequestToken' failed to "
            "satisfy constraint: Member must have length between 32 and 64"
        )
    return token


def tag_list(tags):
    return [
        {"Key": str(tag.get("Key", "")), "Value": str(tag.get("Value", ""))}
        for tag in tags or []
        if isinstance(tag, dict)
    ]


def sts_answer(request_id, account=ACCOUNT):
    return (
        '<GetCallerIdentityResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">\n'
        "  <GetCallerIdentityResult>\n"
        f"    <Arn>{escape(caller_arn(account))}</Arn>\n"
        f"    <UserId>{escape(CALLER_USER_ID)}</UserId>\n"
        f"    <Account>{account}</Account>\n"
        "  </GetCallerIdentityResult>\n"
        "  <ResponseMetadata>\n"
        f"    <RequestId>{request_id}</RequestId>\n"
        "  </ResponseMetadata>\n"
        "</GetCallerIdentityResponse>\n"
    )


def sts_error(code, message, request_id):
    return (
        '<ErrorResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">\n'
        "  <Error>\n"
        "    <Type>Sender</Type>\n"
        f"    <Code>{escape(code)}</Code>\n"
        f"    <Message>{escape(message)}</Message>\n"
        "  </Error>\n"
        f"  <RequestId>{request_id}</RequestId>\n"
        "</ErrorResponse>\n"
    )


class Account:
    """One made-up AWS account: its parameters and its secrets."""

    def __init__(self, account_id, colleague):
        self.id = account_id
        # Who you are in this account.
        self.caller = caller_arn(account_id)
        # Who a change through the control address is from, when it names nobody.
        self.colleague = colleague
        # Name -> the versions of the parameter, oldest first.
        self.parameters = {}
        self.parameter_tags = {}
        # Name -> the secret, with its versions, oldest first.
        self.secrets = {}
        self.ids = 0
        self.operations = {
            "AmazonSSM.DescribeParameters": self.describe_parameters,
            "AmazonSSM.GetParameters": self.get_parameters,
            "AmazonSSM.GetParameter": self.get_parameter,
            "AmazonSSM.GetParameterHistory": self.get_parameter_history,
            "AmazonSSM.PutParameter": self.put_parameter,
            "AmazonSSM.DeleteParameter": self.delete_parameter,
            "secretsmanager.ListSecrets": self.list_secrets,
            "secretsmanager.DescribeSecret": self.describe_secret,
            "secretsmanager.GetSecretValue": self.get_secret_value,
            "secretsmanager.ListSecretVersionIds": self.list_secret_version_ids,
            "secretsmanager.CreateSecret": self.create_secret,
            "secretsmanager.PutSecretValue": self.put_secret_value,
            "secretsmanager.UpdateSecret": self.update_secret,
            "secretsmanager.DeleteSecret": self.delete_secret,
            "secretsmanager.RestoreSecret": self.restore_secret,
            "secretsmanager.TagResource": self.tag_resource,
            "secretsmanager.UpdateSecretVersionStage": self.update_secret_version_stage,
        }

    def parameter_arn(self, name, region):
        return parameter_arn(name, region, self.id)

    def secret_arn(self, name, region):
        return secret_arn(name, region, self.id)

    def allowed(self, name, action, resource):
        """An item with `denied` in its name stands for one that your policy keeps from you."""
        if "denied" in name.lower():
            raise AwsError(
                "AccessDeniedException",
                f"User: {self.caller} is not authorized to perform: {action} on resource: "
                f"{resource} because no identity-based policy allows the {action} action",
                key="Message",
            )

    def new_id(self, name):
        """A version id. The same actions in the same order give the same ids, for demos."""
        self.ids += 1
        # The ids of the first account are the same as before there was a second one.
        where = "" if self.id == ACCOUNT else f".{self.id}"
        return str(uuid.uuid5(uuid.NAMESPACE_DNS, f"{self.ids}.{name}{where}.stand-in.example.com"))

    # --- Parameter Store ---

    def describe_parameters(self, body, region):
        if body.get("Filters"):
            raise invalid("The stand-in does not support Filters. Use ParameterFilters.")
        filters = parameter_filters(body.get("ParameterFilters") or [])
        size = page_size(body, default=10, largest=50)
        start = page_start(
            body, AwsError("InvalidNextToken", "The specified token is not valid.", key="Message")
        )
        # Nothing is shared with this account from another one.
        names = [] if body.get("Shared") else sorted(self.parameters)
        # Like AWS, the stand-in filters one page of parameters at a time. A page can
        # come back with fewer parameters than asked for, even none, and still have a
        # next token. A client has to read on until there is no token.
        page = names[start : start + size]
        answer = {
            "Parameters": [
                self.metadata(name, region)
                for name in page
                if all(
                    filter_matches(key, option, values, name, self.parameters[name][-1])
                    for key, option, values in filters
                )
            ]
        }
        if start + size < len(names):
            answer["NextToken"] = page_token(start + size)
        return answer

    def metadata(self, name, region):
        latest = self.parameters[name][-1]
        entry = {
            "Name": name,
            "ARN": self.parameter_arn(name, region),
            "Type": latest["Type"],
            "LastModifiedDate": latest["LastModifiedDate"],
            "LastModifiedUser": latest["LastModifiedUser"],
            "Version": latest["Version"],
            "Tier": latest["Tier"],
            "Policies": [],
            "DataType": latest["DataType"],
        }
        if latest["KeyId"]:
            entry["KeyId"] = latest["KeyId"]
        if latest["Description"]:
            entry["Description"] = latest["Description"]
        return entry

    def parameter(self, name, selector, region, decrypt):
        """One parameter with its value, as GetParameter and GetParameters give it."""
        versions = self.parameters.get(name)
        if not versions:
            raise AwsError("ParameterNotFound")
        version = versions[-1]
        if selector is not None:
            # A selector is a version number here. The stand-in keeps no labels.
            version = next((v for v in versions if str(v["Version"]) == selector), None)
            if version is None:
                raise AwsError(
                    "ParameterVersionNotFound",
                    f"Systems Manager could not find version {selector} of {name}. Verify the "
                    "version and try again.",
                )
        hide = version["Type"] == "SecureString" and not decrypt
        answer = {
            "Name": name,
            "Type": version["Type"],
            "Value": hidden(name, version, self.id) if hide else version["Value"],
            "Version": version["Version"],
            "LastModifiedDate": version["LastModifiedDate"],
            "ARN": self.parameter_arn(name, region),
            "DataType": version["DataType"],
        }
        if selector is not None:
            answer["Selector"] = f":{selector}"
        return answer

    def get_parameter(self, body, region):
        name, selector = split_selector(need(body, "Name"))
        self.allowed(name, "ssm:GetParameter", self.parameter_arn(name, region))
        return {"Parameter": self.parameter(name, selector, region, bool(body.get("WithDecryption")))}

    def get_parameters(self, body, region):
        names = body.get("Names")
        if not isinstance(names, list) or not names:
            return need({}, "Names")
        if len(names) > 10:
            raise invalid(
                f"1 validation error detected: Value '[{', '.join(map(str, names))}]' at 'names' "
                "failed to satisfy constraint: Member must have length less than or equal to 10."
            )
        asked = [split_selector(str(name)) for name in names]
        # AWS refuses the whole call when you may not read one of the parameters.
        for name, _ in asked:
            self.allowed(name, "ssm:GetParameters", self.parameter_arn(name, region))
        found, unknown = [], []
        for reference, (name, selector) in zip(names, asked):
            try:
                found.append(self.parameter(name, selector, region, bool(body.get("WithDecryption"))))
            except AwsError:
                unknown.append(reference)
        return {"Parameters": found, "InvalidParameters": unknown}

    def get_parameter_history(self, body, region):
        name = need(body, "Name")
        # The history holds the old values, so it is kept from you like the value itself.
        self.allowed(name, "ssm:GetParameterHistory", self.parameter_arn(name, region))
        versions = self.parameters.get(name)
        if not versions:
            raise AwsError("ParameterNotFound")
        size = page_size(body, default=50, largest=50)
        start = page_start(
            body, AwsError("InvalidNextToken", "The specified token is not valid.", key="Message")
        )
        entries = []
        for version in versions[start : start + size]:
            hide = version["Type"] == "SecureString" and not body.get("WithDecryption")
            entry = {
                "Name": name,
                "Type": version["Type"],
                "LastModifiedDate": version["LastModifiedDate"],
                "LastModifiedUser": version["LastModifiedUser"],
                "Value": hidden(name, version, self.id) if hide else version["Value"],
                "Version": version["Version"],
                "Labels": [],
                "Tier": version["Tier"],
                "Policies": [],
                "DataType": version["DataType"],
            }
            if version["KeyId"]:
                entry["KeyId"] = version["KeyId"]
            if version["Description"]:
                entry["Description"] = version["Description"]
            entries.append(entry)
        answer = {"Parameters": entries}
        if start + size < len(versions):
            answer["NextToken"] = page_token(start + size)
        return answer

    def put_parameter(self, body, region, user=None, when=None, check_access=True):
        """Writes a parameter by the rules of AWS.

        `user` and `when` say who wrote it and at what time. They are set for the
        made-up history and for a change through the control address.
        """
        user = user or self.caller
        name = parameter_name(body.get("Name"))
        if check_access:
            self.allowed(name, "ssm:PutParameter", self.parameter_arn(name, region))
        value = body.get("Value")
        if not isinstance(value, str) or not value:
            raise invalid(
                "1 validation error detected: Value '' at 'value' failed to satisfy constraint: "
                "Member must have length greater than or equal to 1."
            )
        for member in ("AllowedPattern", "Policies"):
            if body.get(member):
                raise invalid(f"The stand-in does not support {member}.")
        kind = one_of(body, "Type", PARAMETER_TYPES)
        tier = one_of(body, "Tier", TIERS)
        data_type = body.get("DataType")
        if data_type == "aws:ssm:integration":
            raise invalid("The stand-in does not support the data type aws:ssm:integration.")
        if data_type is not None and data_type not in DATA_TYPES:
            raise invalid(
                f"The following data type is not supported: {data_type}. "
                "(Data type names are all lowercase.)"
            )

        versions = self.parameters.get(name, [])
        old = versions[-1] if versions else None
        if old and not body.get("Overwrite"):
            raise AwsError(
                "ParameterAlreadyExists",
                "The parameter already exists. To overwrite this value, set the overwrite "
                "option in the request to true.",
            )
        if old and body.get("Tags"):
            raise invalid(
                "Invalid request: tags and overwrite can't be used together. To create a "
                "parameter with tags, please remove overwrite flag. To update tags for an "
                "existing parameter, please use AddTagsToResource or RemoveTagsFromResource."
            )

        # The type and the data type of an existing parameter stay when none is sent.
        if kind is None:
            if not old:
                raise invalid("A parameter type is required when you create a parameter.")
            kind = old["Type"]
        if data_type is None:
            data_type = old["DataType"] if old else "text"
        if old and data_type != old["DataType"] and "aws:ec2:image" in (data_type, old["DataType"]):
            raise invalid("You can't change a parameter to or from the data type aws:ec2:image.")
        if kind not in DATA_TYPES[data_type]:
            raise invalid(
                f"The {data_type} data type is not supported for the following input type: {kind}"
            )

        # The key does NOT stay: a SecureString that is written without a key gets the
        # default key, also when the parameter had another key before.
        key_id = body.get("KeyId")
        if kind == "SecureString":
            key_id = key_id or DEFAULT_KEY
        elif key_id:
            raise invalid("KeyId is required for SecureString type parameter only.")

        size = len(value.encode("utf-8"))
        was_advanced = bool(old) and old["Tier"] == "Advanced"
        if tier == "Intelligent-Tiering":
            # Advanced only when something asks for it.
            wants_advanced = was_advanced or size > STANDARD_BYTES or data_type in ADVANCED_ONLY
            tier = "Advanced" if wants_advanced else "Standard"
        elif tier is None:
            tier = "Advanced" if was_advanced else "Standard"
        if tier == "Standard":
            if was_advanced:
                raise invalid(
                    "This parameter uses the advanced-parameter tier. You can't downgrade a "
                    "parameter from the advanced-parameter tier to the standard-parameter tier. "
                    "If necessary, you can delete the advanced parameter and recreate it as a "
                    "standard parameter. Be aware that standard parameters have a value limit "
                    "of 4096 characters."
                )
            if data_type in ADVANCED_ONLY:
                raise invalid(f"The {data_type} data type is only supported for advanced parameters.")
            if size > STANDARD_BYTES:
                raise invalid(
                    "Standard tier parameters support a maximum parameter value of 4096 "
                    "characters. To create a larger parameter value, upgrade the parameter to "
                    "use the advanced-parameter tier. For more information, see "
                    "https://docs.aws.amazon.com/systems-manager/latest/userguide/"
                    "parameter-store-advanced-parameters.html"
                )
        elif size > ADVANCED_BYTES:
            raise invalid(
                "Advanced tier parameters support a maximum parameter value of 8192 characters."
            )

        problem = value_problem(data_type, kind, value)
        if problem:
            raise invalid(problem)

        # AWS does not say what happens to the description when an overwrite sends
        # none. The stand-in assumes that it stays, like the policies, which AWS
        # documents as kept.
        description = body.get("Description")
        if description is None and old:
            description = old["Description"]
        version = {
            "Version": old["Version"] + 1 if old else 1,
            "Value": value,
            "Type": kind,
            "KeyId": key_id,
            "Tier": tier,
            "DataType": data_type,
            "Description": description,
            "LastModifiedDate": round(time.time() if when is None else when, 3),
            "LastModifiedUser": user,
        }
        # Parameter Store keeps the last 100 versions.
        self.parameters[name] = (versions + [version])[-100:]
        if not old:
            self.parameter_tags[name] = tag_list(body.get("Tags"))
        return {"Version": version["Version"], "Tier": tier}

    def delete_parameter(self, body, region):
        name = need(body, "Name")
        self.allowed(name, "ssm:DeleteParameter", self.parameter_arn(name, region))
        if name not in self.parameters:
            raise AwsError("ParameterNotFound")
        del self.parameters[name]
        self.parameter_tags.pop(name, None)
        return {}

    def with_old_key(self, request):
        """Adds the key that a SecureString has now to a write that names none.

        A careful colleague saves like this, so that the key stays.
        """
        versions = self.parameters.get(request.get("Name"))
        if versions and "KeyId" not in request:
            old = versions[-1]
            if old["Type"] == "SecureString" and request.get("Type", "SecureString") == "SecureString":
                return dict(request, KeyId=old["KeyId"])
        return request

    # --- Secrets Manager ---

    def new_secret(self, name, when, description=None, key=None, tags=None):
        secret = {
            "Name": name,
            "Description": description,
            "KmsKeyId": key,
            "Tags": tag_list(tags),
            "CreatedDate": round(when, 3),
            "LastChangedDate": round(when, 3),
            "LastAccessedDate": None,
            "DeletedDate": None,
            "Versions": [],
        }
        self.secrets[name] = secret
        return secret

    def new_version(self, secret, value, when, version_id=None, stages=None):
        """Stores a value as a new version and moves the staging labels to it."""
        version = {
            "VersionId": version_id or self.new_id(secret["Name"]),
            "VersionStages": [],
            "CreatedDate": round(when, 3),
            "LastAccessedDate": None,
            "SecretString": value if isinstance(value, str) else None,
            "SecretBinary": value if isinstance(value, bytes) else None,
        }
        secret["Versions"].append(version)
        for stage in stages or ["AWSCURRENT"]:
            self.move_stage(secret, stage, version)
        secret["LastChangedDate"] = round(when, 3)
        return version

    def move_stage(self, secret, stage, target):
        """Puts a staging label on one version and takes it off the version that had it.

        When AWSCURRENT moves, AWSPREVIOUS goes to the version that was current.
        """
        was = next((v for v in secret["Versions"] if stage in v["VersionStages"]), None)
        if was is target:
            return
        if was is not None:
            was["VersionStages"].remove(stage)
        target["VersionStages"].append(stage)
        if stage == "AWSCURRENT" and was is not None:
            self.move_stage(secret, "AWSPREVIOUS", was)

    def find_secret(self, secret_id):
        """A secret by its name or by its ARN, with or without the six characters at the end."""
        if secret_id in self.secrets:
            return self.secrets[secret_id]
        if secret_id.startswith("arn:"):
            # An ARN of the other account names a secret that is not in this one.
            if secret_id.split(":")[4:5] != [self.id]:
                return None
            tail = secret_id.split(":secret:", 1)[-1]
            for name, secret in self.secrets.items():
                if tail in (name, f"{name}-{secret_suffix(name)}"):
                    return secret
        return None

    def secret(self, body, action=None, deleted_ok=False):
        """The secret that a request names.

        Raises what AWS answers when you may not do `action` on it, when it does
        not exist, and when it is scheduled for deletion.
        """
        secret_id = need(body, "SecretId")
        if action:
            self.allowed(secret_id, action, secret_id)
        secret = self.find_secret(secret_id)
        if secret is None:
            raise secrets_error(
                "ResourceNotFoundException", "Secrets Manager can't find the specified secret."
            )
        if secret["DeletedDate"] is not None and not deleted_ok:
            raise secrets_error(
                "InvalidRequestException",
                "You can't perform this operation on the secret because it was marked for "
                "deletion.",
            )
        return secret

    def describe(self, secret, region, versions_key):
        answer = {
            "ARN": self.secret_arn(secret["Name"], region),
            "Name": secret["Name"],
            "LastChangedDate": secret["LastChangedDate"],
            "Tags": copy.deepcopy(secret["Tags"]),
            # Only the versions that carry a staging label.
            versions_key: {
                version["VersionId"]: list(version["VersionStages"])
                for version in secret["Versions"]
                if version["VersionStages"]
            },
            "CreatedDate": secret["CreatedDate"],
        }
        for member in ("Description", "KmsKeyId", "LastAccessedDate", "DeletedDate"):
            if secret[member]:
                answer[member] = secret[member]
        return answer

    def list_secrets(self, body, region):
        if body.get("Filters"):
            raise secrets_error("InvalidParameterException", "The stand-in does not support Filters.")
        size = page_size(body, default=100, largest=100)
        start = page_start(
            body,
            secrets_error("InvalidNextTokenException", "The specified token is not valid."),
        )
        sort_keys = {
            "created-date": lambda secret: secret["CreatedDate"],
            "last-changed-date": lambda secret: secret["LastChangedDate"],
            "last-accessed-date": lambda secret: secret["LastAccessedDate"] or 0,
            "name": lambda secret: secret["Name"],
        }
        sort_by = one_of(body, "SortBy", tuple(sort_keys)) or "created-date"
        order = one_of(body, "SortOrder", ("asc", "desc")) or "desc"
        listed = [
            secret
            for secret in self.secrets.values()
            if body.get("IncludePlannedDeletion") or secret["DeletedDate"] is None
        ]
        listed.sort(key=lambda secret: secret["Name"])
        listed.sort(key=sort_keys[sort_by], reverse=order == "desc")
        answer = {
            "SecretList": [
                self.describe(secret, region, "SecretVersionsToStages")
                for secret in listed[start : start + size]
            ]
        }
        if start + size < len(listed):
            answer["NextToken"] = page_token(start + size)
        return answer

    def describe_secret(self, body, region):
        return self.describe(self.secret(body, deleted_ok=True), region, "VersionIdsToStages")

    def get_secret_value(self, body, region):
        secret = self.secret(body, "secretsmanager:GetSecretValue")
        version_id, stage = body.get("VersionId"), body.get("VersionStage")
        versions = secret["Versions"]
        if version_id:
            version = next((v for v in versions if v["VersionId"] == version_id), None)
            if version is None:
                raise secrets_error(
                    "ResourceNotFoundException",
                    f"Secrets Manager can't find the specified secret value for VersionId: {version_id}",
                )
            if stage and stage not in version["VersionStages"]:
                raise secrets_error(
                    "InvalidRequestException",
                    "You provided a VersionStage that is not associated to the provided VersionId.",
                )
        else:
            stage = stage or "AWSCURRENT"
            version = next((v for v in versions if stage in v["VersionStages"]), None)
            if version is None:
                raise secrets_error(
                    "ResourceNotFoundException",
                    f"Secrets Manager can't find the specified secret value for staging label: {stage}",
                )
        secret["LastAccessedDate"] = version["LastAccessedDate"] = midnight(time.time())
        answer = {
            "ARN": self.secret_arn(secret["Name"], region),
            "Name": secret["Name"],
            "VersionId": version["VersionId"],
            "VersionStages": list(version["VersionStages"]),
            "CreatedDate": version["CreatedDate"],
        }
        # A binary secret has no text, and a text secret has no bytes.
        if version["SecretBinary"] is not None:
            answer["SecretBinary"] = base64.b64encode(version["SecretBinary"]).decode()
        else:
            answer["SecretString"] = version["SecretString"]
        return answer

    def list_secret_version_ids(self, body, region):
        secret = self.secret(body, deleted_ok=True)
        size = page_size(body, default=100, largest=100)
        start = page_start(
            body,
            secrets_error("InvalidNextTokenException", "The specified token is not valid."),
        )
        # A version without a staging label is deprecated: AWS removes it later.
        listed = [
            version
            for version in reversed(secret["Versions"])
            if body.get("IncludeDeprecated") or version["VersionStages"]
        ]
        entries = []
        for version in listed[start : start + size]:
            entry = {
                "VersionId": version["VersionId"],
                "CreatedDate": version["CreatedDate"],
                "KmsKeyIds": [secret["KmsKeyId"] or "DefaultEncryptionKey"],
            }
            if version["VersionStages"]:
                entry["VersionStages"] = list(version["VersionStages"])
            if version["LastAccessedDate"]:
                entry["LastAccessedDate"] = version["LastAccessedDate"]
            entries.append(entry)
        answer = {
            "Versions": entries,
            "ARN": self.secret_arn(secret["Name"], region),
            "Name": secret["Name"],
        }
        if start + size < len(listed):
            answer["NextToken"] = page_token(start + size)
        return answer

    def version_for_token(self, secret, token, value):
        """The version that an earlier request with the same token made, if any.

        A request that is sent twice must not make two versions.
        """
        version = next((v for v in secret["Versions"] if v["VersionId"] == token), None)
        if version is None:
            return None
        if value in (version["SecretString"], version["SecretBinary"]):
            return version
        raise secrets_error(
            "ResourceExistsException",
            f"You can't use ClientRequestToken {token} because that value is already in use "
            f"for a version of secret {secret['Name']}.",
        )

    def create_secret(self, body, region):
        name = need(body, "Name")
        self.allowed(name, "secretsmanager:CreateSecret", name)
        if not re.fullmatch("[A-Za-z0-9/_+=.@-]{1,512}", name):
            raise secrets_error(
                "InvalidParameterException",
                "Invalid name. Must be a valid name containing alphanumeric characters, or any "
                "of the following: -/_+=.@!",
            )
        value, token = secret_value(body), request_token(body)
        answer = {"ARN": self.secret_arn(name, region), "Name": name}
        existing = self.secrets.get(name)
        if existing is not None:
            if existing["DeletedDate"] is not None:
                raise secrets_error(
                    "InvalidRequestException",
                    "You can't create this secret because a secret with this name is already "
                    "scheduled for deletion.",
                )
            if token and value is not None and self.version_for_token(existing, token, value):
                return dict(answer, VersionId=token)
            raise secrets_error(
                "ResourceExistsException",
                f"The operation failed because the secret {name} already exists.",
            )
        now = time.time()
        secret = self.new_secret(
            name, now, body.get("Description"), body.get("KmsKeyId"), body.get("Tags")
        )
        if value is not None:
            answer["VersionId"] = self.new_version(secret, value, now, token)["VersionId"]
        return answer

    def put_secret_value(self, body, region):
        secret = self.secret(body, "secretsmanager:PutSecretValue")
        value, token = secret_value(body), request_token(body)
        if value is None:
            raise secrets_error(
                "InvalidRequestException", "You must provide either SecretString or SecretBinary."
            )
        version = self.version_for_token(secret, token, value) if token else None
        if version is None:
            version = self.new_version(secret, value, time.time(), token, body.get("VersionStages"))
        return {
            "ARN": self.secret_arn(secret["Name"], region),
            "Name": secret["Name"],
            "VersionId": version["VersionId"],
            "VersionStages": list(version["VersionStages"]),
        }

    def update_secret(self, body, region):
        secret = self.secret(body, "secretsmanager:UpdateSecret")
        value, token = secret_value(body), request_token(body)
        now = time.time()
        for member in ("Description", "KmsKeyId"):
            if body.get(member) is not None:
                secret[member] = body[member]
        secret["LastChangedDate"] = round(now, 3)
        answer = {"ARN": self.secret_arn(secret["Name"], region), "Name": secret["Name"]}
        # A new version is made only when a value is sent.
        if value is not None:
            version = self.version_for_token(secret, token, value) if token else None
            if version is None:
                version = self.new_version(secret, value, now, token)
            answer["VersionId"] = version["VersionId"]
        return answer

    def delete_secret(self, body, region):
        secret_id = need(body, "SecretId")
        self.allowed(secret_id, "secretsmanager:DeleteSecret", secret_id)
        force, days = bool(body.get("ForceDeleteWithoutRecovery")), body.get("RecoveryWindowInDays")
        if force and days is not None:
            raise secrets_error(
                "InvalidParameterException",
                "You can't use ForceDeleteWithoutRecovery in conjunction with RecoveryWindowInDays.",
            )
        if days is None:
            days = 30
        if isinstance(days, bool) or not isinstance(days, int) or not 7 <= days <= 30:
            raise secrets_error(
                "InvalidParameterException",
                "The RecoveryWindowInDays value must be between 7 and 30 days (inclusive).",
            )
        now = round(time.time(), 3)
        secret = self.find_secret(secret_id)
        if secret is None:
            # AWS does not report a missing secret when it is deleted without recovery.
            if force:
                return {"ARN": self.secret_arn(secret_id, region), "Name": secret_id, "DeletionDate": now}
            raise secrets_error(
                "ResourceNotFoundException", "Secrets Manager can't find the specified secret."
            )
        answer = {"ARN": self.secret_arn(secret["Name"], region), "Name": secret["Name"]}
        if force:
            del self.secrets[secret["Name"]]
            return dict(answer, DeletionDate=now)
        if secret["DeletedDate"] is not None:
            raise secrets_error(
                "InvalidRequestException",
                "You tried to perform the operation on a secret that's currently marked deleted.",
            )
        # The secret stays, marked as deleted, until the recovery window is over.
        secret["DeletedDate"] = secret["LastChangedDate"] = now
        return dict(answer, DeletionDate=round(now + days * DAY, 3))

    def restore_secret(self, body, region):
        secret = self.secret(body, "secretsmanager:RestoreSecret", deleted_ok=True)
        if secret["DeletedDate"] is not None:
            secret["DeletedDate"] = None
            secret["LastChangedDate"] = round(time.time(), 3)
        return {"ARN": self.secret_arn(secret["Name"], region), "Name": secret["Name"]}

    def tag_resource(self, body, region):
        secret = self.secret(body, "secretsmanager:TagResource")
        new = tag_list(body.get("Tags"))
        if not new:
            return need({}, "Tags")
        # A tag with a key that is already there replaces it.
        keys = [tag["Key"] for tag in new]
        secret["Tags"] = [tag for tag in secret["Tags"] if tag["Key"] not in keys] + new
        secret["LastChangedDate"] = round(time.time(), 3)
        return {}

    def update_secret_version_stage(self, body, region):
        secret = self.secret(body, "secretsmanager:UpdateSecretVersionStage")
        stage = need(body, "VersionStage")
        remove_from, move_to = body.get("RemoveFromVersionId"), body.get("MoveToVersionId")
        versions = {version["VersionId"]: version for version in secret["Versions"]}
        for version_id in (remove_from, move_to):
            if version_id and version_id not in versions:
                raise secrets_error(
                    "ResourceNotFoundException",
                    f"Secrets Manager can't find the specified secret version: {version_id}",
                )
        holder = next((v for v in secret["Versions"] if stage in v["VersionStages"]), None)
        held_by = holder["VersionId"] if holder else None
        if remove_from and remove_from != held_by:
            raise secrets_error(
                "InvalidParameterException",
                f"The staging label {stage} is not attached to version {remove_from}.",
            )
        if not remove_from and not move_to:
            raise secrets_error(
                "InvalidParameterException",
                "Give RemoveFromVersionId, MoveToVersionId or both.",
            )
        # A label that is in use moves only when the request names the version it leaves.
        if not remove_from and held_by and held_by != move_to:
            raise secrets_error(
                "InvalidParameterException",
                f"The parameter RemoveFromVersionId can't be empty. Staging label {stage} is "
                f"currently attached to version {held_by}, so you must explicitly reference "
                "that version in RemoveFromVersionId.",
            )
        if move_to:
            self.move_stage(secret, stage, versions[move_to])
        elif stage == "AWSCURRENT":
            raise secrets_error(
                "InvalidParameterException",
                "You can only move staging label AWSCURRENT to a different secret version. "
                "It can't be completely removed.",
            )
        else:
            holder["VersionStages"].remove(stage)
        secret["LastChangedDate"] = round(time.time(), 3)
        return {"ARN": self.secret_arn(secret["Name"], region), "Name": secret["Name"]}

    # --- What the control address asks of one account ---

    def change(self, request):
        """Writes a new version, as if a colleague had saved the item."""
        kind, name, value = request.get("kind"), request.get("name"), request.get("value")
        if kind not in ("parameter", "secret"):
            raise ValueError('`kind` must be "parameter" or "secret".')
        if not isinstance(name, str) or not isinstance(value, str) or not name or not value:
            raise ValueError("`name` and `value` must be texts that are not empty.")
        if kind == "secret":
            # Secrets Manager does not record who made a version, so `user` has no use here.
            secret = self.secrets.get(name) or self.new_secret(name, time.time())
            version = self.new_version(secret, value, time.time())
            return {"Name": name, "VersionId": version["VersionId"]}
        write = {"Name": name, "Value": value, "Overwrite": True}
        if name not in self.parameters:
            write["Type"] = "String"
        members = {
            "type": "Type",
            "description": "Description",
            "data_type": "DataType",
            "tier": "Tier",
            "key_id": "KeyId",
        }
        for key, member in members.items():
            if request.get(key) is not None:
                write[member] = request[key]
        user = request.get("user") or self.colleague
        answer = self.put_parameter(
            self.with_old_key(write), DEFAULT_REGION, user=user, check_access=False
        )
        return dict(answer, Name=name)

    def state(self):
        """Everything that the account stores, to check the result of a test."""
        parameters = {}
        for name, versions in self.parameters.items():
            parameters[name] = dict(versions[-1], History=copy.deepcopy(versions))
        secrets = {}
        for name, secret in self.secrets.items():
            shown = copy.deepcopy(secret)
            for version in shown["Versions"]:
                # Bytes can't be written as JSON. They are shown as base64, as AWS does.
                if version["SecretBinary"] is not None:
                    version["SecretBinary"] = base64.b64encode(version["SecretBinary"]).decode()
                if "AWSCURRENT" in version["VersionStages"]:
                    shown["SecretString"] = version["SecretString"]
                    shown["SecretBinary"] = version["SecretBinary"]
            secrets[name] = shown
        return {"account": self.id, "parameters": parameters, "secrets": secrets}


class StandIn:
    """The two made-up AWS accounts, and the test switches that hold for both."""

    def __init__(self, delay=0.0, throttle=0, with_denied=False, quiet=False):
        self.lock = threading.RLock()
        self.print_lock = threading.Lock()
        self.started = time.time()
        # Seconds to wait before each AWS call is answered.
        self.delay = delay
        # How many more GetParameters calls are refused as too many.
        self.throttle = throttle
        self.expired = False
        self.quiet = quiet
        # How often each operation was called, in both accounts together.
        self.calls = {}
        self.accounts = {
            "first": Account(ACCOUNT, MAYA),
            "second": Account(SECOND_ACCOUNT, INES),
        }
        seed(self.accounts["first"], self.started, with_denied)
        seed_ledger(self.accounts["first"], self.accounts["second"], self.started)

    # --- What every call goes through ---

    def report(self, operation, request, account="first"):
        """Prints a request on one line, for whoever watches or tests.

        A request to the second account says so after the operation.
        """
        if self.quiet:
            return
        where = "" if account == "first" else f"@{account}"
        line = f"{operation}{where} {json.dumps(request)}\n"
        with self.print_lock:
            try:
                sys.stdout.write(line)
                sys.stdout.flush()
            except (OSError, ValueError):
                # Nobody reads the lines any more.
                self.quiet = True

    def arrive(self, operation):
        """Counts a call and makes it wait. Says whether the sign-in has expired."""
        time.sleep(self.delay)
        with self.lock:
            self.calls[operation] = self.calls.get(operation, 0) + 1
            return self.expired

    def call(self, target, body, region, account="first"):
        """Answers a call to Parameter Store or Secrets Manager, or raises its error."""
        operation = target.rpartition(".")[2]
        if self.arrive(operation):
            raise AwsError("ExpiredTokenException", EXPIRED)
        with self.lock:
            if target == "AmazonSSM.GetParameters" and self.throttle > 0:
                self.throttle -= 1
                raise AwsError("ThrottlingException", "Rate exceeded")
            operations = self.accounts[account].operations
            if target not in operations:
                raise AwsError(
                    "UnknownOperationException",
                    f"The stand-in does not know the operation {target}.",
                )
            return operations[target](body, region)

    def call_sts(self, form, request_id, account="first"):
        """Answers a call to STS: the HTTP status and the XML."""
        action = form.get("Action", "")
        if self.arrive(action or "STS"):
            # STS names this error ExpiredToken; the other two services say ExpiredTokenException.
            return 403, sts_error("ExpiredToken", EXPIRED, request_id)
        if action != "GetCallerIdentity":
            message = f"The stand-in does not know the STS action {action}."
            return 400, sts_error("InvalidAction", message, request_id)
        return 200, sts_answer(request_id, self.accounts[account].id)

    # --- The control address, for tests ---

    def control(self, request):
        """Does what a test asks through the control address. Returns the answer."""
        action = request.get("action")
        with self.lock:
            if action in ("state", "change"):
                # These two are about one account: the first, unless the request names the second.
                name = request.get("account", "first")
                if name not in self.accounts:
                    raise ValueError('`account` must be "first" or "second".')
                account = self.accounts[name]
                if action == "change":
                    return account.change(request)
                return dict(
                    account.state(),
                    expired=self.expired,
                    delay=self.delay,
                    throttle=self.throttle,
                    calls=dict(self.calls),
                )
            if action in ("expire", "renew"):
                self.expired = action == "expire"
                return {"expired": self.expired}
            if action == "delay":
                seconds = request.get("seconds")
                if isinstance(seconds, bool) or not isinstance(seconds, (int, float)) or seconds < 0:
                    raise ValueError("`seconds` must be a number, 0 or more.")
                self.delay = float(seconds)
                return {"delay": self.delay}
        raise ValueError(
            f"Unknown action {action!r}. Use change, expire, renew, delay or state."
        )


# --- The made-up data ---


def sso(role, person, account=ACCOUNT):
    """The name that AWS records for someone who signed in with single sign-on."""
    return f"arn:aws:sts::{account}:assumed-role/AWSReservedSSO_{role}/{person}"


# The made-up colleagues who wrote the history.
MAYA = sso("Developer_abcdef0123456789", "maya.rivera@example.com")
LEO = sso("Developer_abcdef0123456789", "leo.fischer@example.com")
PRIYA = sso("PlatformAdmin_0123456789abcdef", "priya.nair@example.com")
BOT = f"arn:aws:iam::{ACCOUNT}:user/deploy-bot"
# And those of the second account. Fewer people may change production.
INES = sso("ProdOperator_fedcba9876543210", "ines.costa@example.com", SECOND_ACCOUNT)
OMAR = sso("ProdOperator_fedcba9876543210", "omar.haddad@example.com", SECOND_ACCOUNT)
PROD_BOT = f"arn:aws:iam::{SECOND_ACCOUNT}:user/deploy-bot"


class Seed:
    """Writes made-up items into one account. Every time is counted back from `started`."""

    def __init__(self, account, started):
        self.account = account
        self.started = started

    def parameter(self, name, kind, description, *versions, **settings):
        """Stores a parameter with its history.

        A version is (age in seconds, who, value), oldest first. A fourth item
        names what else that version changed, such as the type.
        """
        for number, (age, who, value, *more) in enumerate(versions):
            write = {"Name": name, "Value": value, "Overwrite": True}
            if number == 0:
                write.update(settings, Type=kind, Description=description)
            for changes in more:
                write.update(changes)
            self.account.put_parameter(
                self.account.with_old_key(write),
                DEFAULT_REGION,
                user=who,
                when=self.started - age,
                check_access=False,
            )

    def document(self, name, description, *versions):
        """Stores a parameter that holds a .env file.

        A version is (age, who, lines): the lines to set, or to drop when the
        value is None.
        """
        lines, stored = {}, []
        for age, who, changes, *more in versions:
            for key, value in changes.items():
                if value is None:
                    lines.pop(key, None)
                else:
                    lines[key] = value
            text = "\n".join(f"{key}={value}" for key, value in lines.items())
            stored.append((age, who, text, *more))
        self.parameter(name, "String", description, *stored)

    def secret(self, name, description, tags, *versions, key=None, read=None, deleted=None):
        """Stores a secret with its versions: (age in seconds, value), oldest first.

        `read` and `deleted` say how long ago it was last read and deleted.
        """
        made = self.account.new_secret(
            name,
            self.started - versions[0][0],
            description,
            key,
            [{"Key": tag, "Value": text} for tag, text in tags.items()],
        )
        for age, value in versions:
            self.account.new_version(made, value, self.started - age)
        if read is not None:
            day = midnight(self.started - read)
            made["LastAccessedDate"] = made["Versions"][-1]["LastAccessedDate"] = day
        if deleted is not None:
            made["DeletedDate"] = made["LastChangedDate"] = round(self.started - deleted, 3)


def seed(account, started, with_denied):
    """Fills the first account with data that looks like a real team's, and is not.

    Two products, shop and billing, live in four environments: dev, qa, uat and
    prod. The environments differ the way they do in real life, so that
    comparing and promoting have something to show. Every time is counted back
    from the moment the stand-in starts.
    """
    to = Seed(account, started)
    parameter, document, secret = to.parameter, to.document, to.secret

    def site(env):
        """The public host of an environment."""
        return "example.com" if env == "prod" else f"{env}.example.com"

    # shop: the .env file of each environment.

    def shop(env, debug, log_level, pool, payments):
        return {
            "APP_ENV": env,
            "DEBUG": debug,
            "LOG_LEVEL": log_level,
            "PORT": "8080",
            "DB_HOST": f"db.{env}.example.com",
            "DB_PORT": "5432",
            "DB_NAME": f"shop_{env}",
            "DB_USER": "shop_app",
            "DB_POOL_SIZE": pool,
            "API_BASE_URL": f"https://api.{site(env)}",
            "PAYMENT_API_URL": payments,
            "LEGACY_CART": "true",
        }

    def cache(env, minutes):
        return {
            "REDIS_URL": f"redis://cache.{env}.example.com:6379/0",
            "SESSION_TTL_MINUTES": minutes,
        }

    def mail(env):
        return {"LEGACY_CART": None, "SMTP_HOST": f"mail.{env}.example.com", "SMTP_PORT": "587"}

    sandbox, live = "https://sandbox.payments.example.com", "https://payments.example.com"

    # dev is ahead: its last two versions add keys that qa does not have yet.
    document(
        "/dev/shop/env",
        "Shop service",
        (150 * DAY, BOT, shop("dev", "true", "debug", "5", sandbox)),
        (95 * DAY, MAYA, cache("dev", "120")),
        (41 * DAY, LEO, {"DB_POOL_SIZE": "10"}, {"Description": "Settings of the shop service (dev)"}),
        (9 * DAY, BOT, mail("dev")),
        (26 * HOUR, PRIYA, {"NEW_CHECKOUT_ENABLED": "true"}),
        (
            12 * MINUTE,
            MAYA,
            {"SEARCH_API_URL": "https://search.dev.example.com", "SESSION_TTL_MINUTES": "240"},
        ),
    )
    document(
        "/qa/shop/env",
        "Settings of the shop service (qa)",
        (140 * DAY, BOT, shop("qa", "false", "info", "10", sandbox)),
        (90 * DAY, BOT, cache("qa", "60")),
        (8 * DAY, LEO, mail("qa")),
        (3 * DAY, MAYA, {"DB_POOL_SIZE": "15"}),
    )
    document(
        "/uat/shop/env",
        "Settings of the shop service (uat)",
        (120 * DAY, BOT, shop("uat", "false", "info", "10", sandbox)),
        (60 * DAY, PRIYA, cache("uat", "60")),
        (6 * DAY, BOT, mail("uat")),
    )
    # CDN_URL exists only in prod.
    document(
        "/prod/shop/env",
        "Settings of the shop service (prod)",
        (118 * DAY, BOT, shop("prod", "false", "info", "30", live)),
        (88 * DAY, PRIYA, cache("prod", "30")),
        (30 * DAY, PRIYA, {"CDN_URL": "https://cdn.example.com", "DB_POOL_SIZE": "40"}),
        (7 * DAY, BOT, mail("prod")),
        (2 * DAY, PRIYA, {"LOG_LEVEL": "warn"}),
    )

    # shop: feature flags, a JSON document. JSON needs an Advanced parameter.

    def flags(new_checkout, recommendations, gift_cards, max_amount, search=None):
        value = {
            "new_checkout": new_checkout,
            "recommendations": recommendations,
            "gift_cards": {"enabled": gift_cards, "max_amount": max_amount},
        }
        if search:
            value["search"] = search
        return json.dumps(value, indent=2)

    as_json = {"DataType": "json", "Tier": "Advanced"}
    # In dev it started as plain text. Its second version made it JSON.
    parameter(
        "/dev/shop/feature-flags",
        "String",
        "Feature flags of the shop (dev)",
        (100 * DAY, MAYA, flags(False, False, False, 100)),
        (55 * DAY, LEO, flags(False, False, True, 100), as_json),
        (10 * DAY, MAYA, flags(True, False, True, 100)),
        (50 * MINUTE, PRIYA, flags(True, True, True, 250, search="v2")),
    )
    parameter(
        "/qa/shop/feature-flags",
        "String",
        "Feature flags of the shop (qa)",
        (54 * DAY, LEO, flags(False, False, False, 100)),
        (9 * DAY, MAYA, flags(True, False, False, 100)),
        (30 * HOUR, MAYA, flags(True, False, True, 100)),
        **as_json,
    )
    parameter(
        "/uat/shop/feature-flags",
        "String",
        "Feature flags of the shop (uat)",
        (53 * DAY, PRIYA, flags(False, False, False, 100)),
        (21 * DAY, PRIYA, flags(False, False, True, 100)),
        (5 * DAY, BOT, flags(True, False, True, 100)),
        **as_json,
    )
    # In prod, gift cards were turned on and turned off again a day later.
    parameter(
        "/prod/shop/feature-flags",
        "String",
        "Feature flags of the shop (prod)",
        (52 * DAY, BOT, flags(False, False, False, 100)),
        (19 * DAY, PRIYA, flags(False, False, True, 100)),
        (18 * DAY, PRIYA, flags(False, False, False, 100)),
        **as_json,
    )

    # shop: the web sites that may call the API, a StringList.

    def origins(env, *more):
        return ",".join((f"https://shop.{site(env)}", f"https://admin.{site(env)}") + more)

    # In dev it was a String with one site first. Its second version made it a list.
    parameter(
        "/dev/shop/allowed-origins",
        "String",
        "Web sites that may call the shop API (dev)",
        (99 * DAY, MAYA, "https://shop.dev.example.com"),
        (40 * DAY, LEO, origins("dev"), {"Type": "StringList"}),
        (3 * DAY, MAYA, origins("dev", "https://preview.dev.example.com")),
    )
    for env, age in (("qa", 98), ("uat", 97)):
        parameter(
            f"/{env}/shop/allowed-origins",
            "StringList",
            f"Web sites that may call the shop API ({env})",
            (age * DAY, BOT, origins(env)),
        )
    parameter(
        "/prod/shop/allowed-origins",
        "StringList",
        "Web sites that may call the shop API (prod)",
        (96 * DAY, BOT, origins("prod")),
        (33 * DAY, PRIYA, origins("prod", "https://www.example.com")),
    )

    # shop: a token, a SecureString under the team's key.

    team_key = {"KeyId": "alias/shop-key"}
    # In dev it was first written without a key, so it got the default key.
    parameter(
        "/dev/shop/api-token",
        "SecureString",
        "Token for the shop API (dev)",
        (97 * DAY, LEO, "demo-only-token-dev-1"),
        (62 * DAY, PRIYA, "demo-only-token-dev-1", team_key),
        (16 * DAY, BOT, "demo-only-token-dev-2"),
    )
    for env in ("qa", "uat", "prod"):
        parameter(
            f"/{env}/shop/api-token",
            "SecureString",
            f"Token for the shop API ({env})",
            (61 * DAY, PRIYA, f"demo-only-token-{env}-1"),
            (16 * DAY, BOT, f"demo-only-token-{env}-2"),
            **team_key,
        )

    # shop: a switch that exists in dev and qa only. It was not promoted further.
    parameter(
        "/dev/shop/maintenance-mode",
        "String",
        "Shows the maintenance page when true",
        (45 * DAY, LEO, "false"),
        (8 * DAY, MAYA, "true"),
        (7 * DAY, MAYA, "false"),
        DataType="boolean",
    )
    parameter(
        "/qa/shop/maintenance-mode",
        "String",
        "Shows the maintenance page when true",
        (44 * DAY, LEO, "false"),
        DataType="boolean",
    )

    # billing: the .env file of each environment, and a number.

    def billing(env, debug, log_level, workers):
        return {
            "APP_ENV": env,
            "DEBUG": debug,
            "LOG_LEVEL": log_level,
            "PORT": "8090",
            "DB_HOST": f"billing-db.{env}.example.com",
            "DB_PORT": "5432",
            "DB_NAME": f"billing_{env}",
            "INVOICE_BUCKET": f"billing-invoices-{env}",
            "TAX_SERVICE_URL": f"https://tax.{site(env)}",
            "CURRENCY": "EUR",
            "PDF_WORKERS": workers,
        }

    def sender(env):
        return {"INVOICE_EMAIL_FROM": f"billing@{site(env)}"}

    retry = {"RETRY_FAILED_PAYMENTS": "true"}

    document(
        "/dev/billing/env",
        "Settings of the billing service (dev)",
        (130 * DAY, BOT, billing("dev", "true", "debug", "1")),
        (70 * DAY, LEO, sender("dev")),
        (20 * DAY, MAYA, dict(retry, PDF_WORKERS="2")),
        (4 * HOUR, LEO, {"TAX_SERVICE_URL": "https://tax-v2.dev.example.com"}),
    )
    document(
        "/qa/billing/env",
        "Settings of the billing service (qa)",
        (125 * DAY, BOT, billing("qa", "false", "info", "2")),
        (65 * DAY, BOT, sender("qa")),
        (15 * DAY, LEO, retry),
    )
    document(
        "/uat/billing/env",
        "Settings of the billing service (uat)",
        (110 * DAY, BOT, billing("uat", "false", "info", "2")),
        (50 * DAY, PRIYA, sender("uat")),
        (12 * DAY, BOT, retry),
    )
    document(
        "/prod/billing/env",
        "Settings of the billing service (prod)",
        (105 * DAY, BOT, billing("prod", "false", "info", "4")),
        (45 * DAY, PRIYA, sender("prod")),
        (11 * DAY, BOT, retry),
        (36 * HOUR, PRIYA, {"PDF_WORKERS": "8"}),
    )
    for env, value in (("dev", "2"), ("qa", "3"), ("uat", "3")):
        parameter(
            f"/{env}/billing/max-retries",
            "String",
            "How often a failed payment is tried again",
            (80 * DAY, LEO, value),
            DataType="integer",
        )
    parameter(
        "/prod/billing/max-retries",
        "String",
        "How often a failed payment is tried again",
        (80 * DAY, LEO, "3"),
        (14 * DAY, PRIYA, "5"),
        DataType="integer",
    )

    # Secrets.

    def login(env, number):
        fields = {
            "username": "shop_app",
            "password": f"demo-only-password-{number}",
            "host": f"db.{env}.example.com",
            "port": 5432,
            "dbname": f"shop_{env}",
        }
        return json.dumps(fields, separators=(",", ":"))

    def provider(number, timeout):
        fields = {
            "api_url": "https://api.payments.example.com",
            "client_id": "billing-prod",
            "client_secret": f"demo-only-client-secret-{number}",
            "timeout_seconds": timeout,
        }
        return json.dumps(fields, separators=(",", ":"))

    def mailbox(number):
        fields = {
            "host": "smtp.dev.example.com",
            "username": "shop-mailer",
            "password": f"demo-only-password-{number}",
        }
        return json.dumps(fields, separators=(",", ":"))

    def license_file(issue):
        """Made-up bytes that are not text, for a binary secret."""
        return b"\x89DEMO\x00" + bytes(range(16)) + f" made-up license file, issue {issue}".encode()

    secret(
        "dev/shop/db",
        "Database login of the shop service (dev)",
        {"team": "shop", "env": "dev"},
        (150 * DAY, login("dev", 1)),
        (60 * DAY, login("dev", 2)),
        (5 * DAY, login("dev", 3)),
        read=0,
    )
    secret(
        "qa/shop/db",
        "Database login of the shop service (qa)",
        {"team": "shop", "env": "qa"},
        (140 * DAY, login("qa", 1)),
        (30 * DAY, login("qa", 2)),
        read=2 * DAY,
    )
    secret(
        "uat/shop/db",
        "Database login of the shop service (uat)",
        {"team": "shop", "env": "uat"},
        (120 * DAY, login("uat", 1)),
        (28 * DAY, login("uat", 2)),
    )
    secret(
        "prod/shop/db",
        "Database login of the shop service (prod)",
        {"team": "shop", "env": "prod", "owner": "platform"},
        (118 * DAY, login("prod", 1)),
        (90 * DAY, login("prod", 2)),
        (45 * DAY, login("prod", 3)),
        (6 * HOUR, login("prod", 4)),
        key="alias/shop-key",
        read=0,
    )
    secret(
        "dev/shop/webhook-token",
        "Token that signs the webhooks of the shop (dev)",
        {"team": "shop", "env": "dev"},
        (75 * DAY, "demo-only-webhook-token-1"),
        (3 * DAY, "demo-only-webhook-token-2"),
    )
    secret(
        "prod/billing/api",
        "Login for the payment provider (prod)",
        {"team": "billing", "env": "prod"},
        (105 * DAY, provider(1, 30)),
        (40 * DAY, provider(2, 30)),
        (26 * HOUR, provider(2, 45)),
        read=DAY,
    )
    secret(
        "dev/shop/old-smtp",
        "Mail server login. The mail service replaced it.",
        {"team": "shop", "env": "dev"},
        (200 * DAY, mailbox(1)),
        (100 * DAY, mailbox(2)),
        deleted=3 * DAY,
    )
    secret(
        "prod/billing/license-file",
        "License file of the invoice library (binary)",
        {"team": "billing", "env": "prod"},
        (85 * DAY, license_file(1)),
        (15 * DAY, license_file(2)),
    )

    if with_denied:
        why = "Answers AccessDeniedException, to test how an error is shown"
        parameter(
            "/prod/shop/denied-by-policy",
            "SecureString",
            why,
            (20 * DAY, PRIYA, "demo-only-token-that-you-cannot-read"),
            **team_key,
        )
        secret(
            "prod/shop/denied-by-policy",
            why,
            {"team": "shop", "env": "prod"},
            (20 * DAY, "demo-only-value-that-you-cannot-read"),
        )


def seed_ledger(dev, prod, started):
    """Adds the product ledger, whose environments are separate AWS accounts.

    The names are the same in both accounts: the first account holds the dev
    values and the second the production values. The two differ the way they
    do in real life, so that comparing and copying between accounts have
    something to show.
    """
    in_dev, in_prod = Seed(dev, started), Seed(prod, started)

    def ledger(env, host, debug, log_level, pool):
        return {
            "APP_ENV": env,
            "DEBUG": debug,
            "LOG_LEVEL": log_level,
            "PORT": "8100",
            "DB_HOST": f"ledger-db.{host}",
            "DB_PORT": "5432",
            "DB_NAME": "ledger",
            "DB_USER": "ledger_app",
            "DB_POOL_SIZE": pool,
            "API_BASE_URL": f"https://ledger-api.{host}",
            "AUDIT_LOG_URL": f"https://audit.{host}",
            "EXPORT_BUCKET": f"ledger-exports-{env}",
            "CURRENCY": "EUR",
        }

    # dev is ahead: its last version adds two keys that production does not have yet.
    in_dev.document(
        "/ledger/env",
        "Settings of the ledger service",
        (135 * DAY, BOT, ledger("dev", "dev.example.com", "true", "debug", "5")),
        (48 * DAY, LEO, {"DB_POOL_SIZE": "10", "CLOSE_BOOKS_AT": "23:30"}),
        (
            22 * HOUR,
            MAYA,
            {"BATCH_EXPORT_ENABLED": "true", "REPORTS_API_URL": "https://reports.dev.example.com"},
        ),
    )
    # READ_REPLICA_HOST exists only in production.
    in_prod.document(
        "/ledger/env",
        "Settings of the ledger service",
        (128 * DAY, PROD_BOT, ledger("prod", "example.com", "false", "info", "30")),
        (
            40 * DAY,
            OMAR,
            {
                "DB_POOL_SIZE": "40",
                "CLOSE_BOOKS_AT": "23:30",
                "READ_REPLICA_HOST": "ledger-db-replica.example.com",
            },
        ),
        (4 * DAY, INES, {"LOG_LEVEL": "warn"}),
    )

    def flags(batch_export, multi_currency, max_rows, reports=None):
        value = {
            "batch_export": batch_export,
            "multi_currency": multi_currency,
            "export": {"format": "csv", "max_rows": max_rows},
        }
        if reports:
            value["reports"] = reports
        return json.dumps(value, indent=2)

    as_json = {"DataType": "json", "Tier": "Advanced"}
    in_dev.parameter(
        "/ledger/feature-flags",
        "String",
        "Feature flags of the ledger",
        (90 * DAY, LEO, flags(False, False, 10000)),
        (20 * DAY, MAYA, flags(True, False, 10000)),
        (3 * HOUR, PRIYA, flags(True, True, 50000, reports="v2")),
        **as_json,
    )
    in_prod.parameter(
        "/ledger/feature-flags",
        "String",
        "Feature flags of the ledger",
        (85 * DAY, PROD_BOT, flags(False, False, 10000)),
        (12 * DAY, INES, flags(False, False, 25000)),
        **as_json,
    )

    ledger_key = {"KeyId": "alias/ledger-key"}
    in_dev.parameter(
        "/ledger/api-token",
        "SecureString",
        "Token for the ledger API",
        (88 * DAY, PRIYA, "demo-only-token-ledger-dev-1"),
        (13 * DAY, BOT, "demo-only-token-ledger-dev-2"),
        **ledger_key,
    )
    in_prod.parameter(
        "/ledger/api-token",
        "SecureString",
        "Token for the ledger API",
        (87 * DAY, OMAR, "demo-only-token-ledger-prod-1"),
        (13 * DAY, PROD_BOT, "demo-only-token-ledger-prod-2"),
        **ledger_key,
    )

    def login(host, number, **more):
        fields = {
            "username": "ledger_app",
            "password": f"demo-only-password-{number}",
            "host": f"ledger-db.{host}",
            "port": 5432,
            "dbname": "ledger",
        }
        return json.dumps(dict(fields, **more), separators=(",", ":"))

    in_dev.secret(
        "ledger/db",
        "Database login of the ledger service",
        {"team": "ledger", "env": "dev"},
        (135 * DAY, login("dev.example.com", 1)),
        (25 * DAY, login("dev.example.com", 2)),
        read=DAY,
    )
    # Production reads over TLS, and its password was changed more often.
    in_prod.secret(
        "ledger/db",
        "Database login of the ledger service",
        {"team": "ledger", "env": "prod", "owner": "platform"},
        (128 * DAY, login("example.com", 1)),
        (70 * DAY, login("example.com", 2, sslmode="require")),
        (9 * DAY, login("example.com", 3, sslmode="require")),
        key="alias/ledger-key",
        read=0,
    )


# --- HTTP ---


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        # A client that hangs up before its answer is ready (ssm-tui was closed) is
        # not worth a report.
        if not isinstance(sys.exc_info()[1], ConnectionError):
            super().handle_error(request, client_address)


class Handler(BaseHTTPRequestHandler):
    # The AWS SDK keeps its connections open, which needs HTTP/1.1.
    protocol_version = "HTTP/1.1"
    server_version = "stand-in"
    sys_version = ""

    def log_message(self, format, *args):
        """Silent: the stand-in reports each request itself, on standard output."""

    def do_GET(self):
        self.answer(200, "text/plain; charset=utf-8", ABOUT)

    def do_POST(self):
        text = "text/plain; charset=utf-8"
        try:
            length = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            length = -1
        if not 0 <= length <= MAX_BODY:
            # What is left unread makes the connection useless for a next request.
            self.close_connection = not self.discard(length)
            self.answer(413, text, "The request is too large for the stand-in.\n")
            return
        raw = self.rfile.read(length).decode("utf-8", "replace")
        # A web page must not drive the stand-in. A browser names the page that
        # sends a request in Origin. And a page can reach a local server through a
        # name that points here, so only the local names of this computer count.
        host = (self.headers.get("Host") or "").rsplit(":", 1)[0]
        if host not in ("127.0.0.1", "localhost") or self.headers.get("Origin"):
            self.answer(403, text, "The stand-in refused this request.\n")
            return
        if self.path == "/__control":
            self.control(raw)
        elif self.headers.get("X-Amz-Target"):
            self.aws_json(self.headers["X-Amz-Target"], raw)
        else:
            self.aws_query(raw)

    def discard(self, length):
        """Reads a body that is too large and throws it away. False when it gives up.

        A client that is cut off while it still sends may never see the answer.
        """
        if not 0 < length <= 64 * MAX_BODY:
            return False
        while length > 0:
            chunk = self.rfile.read(min(length, 65536))
            if not chunk:
                return False
            length -= len(chunk)
        return True

    def answer(self, status, content_type, text, request_id=None):
        data = text.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("x-amzn-RequestId", request_id or str(uuid.uuid4()))
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def region(self):
        """The Region that the request was signed for. The ARNs in the answer carry it."""
        signed = re.search(
            r"Credential=[^/\s]+/[0-9]{8}/([a-z0-9-]+)/", self.headers.get("Authorization") or ""
        )
        return signed.group(1) if signed else DEFAULT_REGION

    def account(self):
        """The account that the request is for: the access key id that signed it says which."""
        signed = re.search(r"Credential=([^/\s]+)/", self.headers.get("Authorization") or "")
        if signed and signed.group(1).startswith(SECOND_KEY_START):
            return "second"
        return "first"

    def aws_json(self, target, raw):
        """Parameter Store and Secrets Manager: JSON in, JSON out."""
        stand_in = self.server.stand_in
        operation = target.rpartition(".")[2]
        account = self.account()
        json_type = "application/x-amz-json-1.1"
        try:
            body = json.loads(raw or "{}")
            if not isinstance(body, dict):
                raise ValueError("not an object")
        except ValueError:
            stand_in.report(operation, raw, account)
            error = AwsError("SerializationException", "The request is not a JSON object.")
            self.answer(error.status, json_type, json.dumps(error.body()))
            return
        stand_in.report(operation, body, account)
        try:
            status, answer = 200, stand_in.call(target, body, self.region(), account)
        except AwsError as error:
            status, answer = error.status, error.body()
        except Exception as error:  # A mistake in the stand-in: say so, and keep serving.
            traceback.print_exc()
            failure = AwsError("InternalFailure", f"The stand-in failed: {error!r}", status=500)
            status, answer = failure.status, failure.body()
        self.answer(status, json_type, json.dumps(answer))

    def aws_query(self, raw):
        """STS: a form in, XML out."""
        stand_in = self.server.stand_in
        form = {key: values[0] for key, values in parse_qs(raw).items()}
        account = self.account()
        stand_in.report(form.get("Action") or "UnknownRequest", form, account)
        request_id = str(uuid.uuid4())
        status, xml = stand_in.call_sts(form, request_id, account)
        self.answer(status, "text/xml", xml, request_id)

    def control(self, raw):
        stand_in = self.server.stand_in
        json_type = "application/json"
        try:
            request = json.loads(raw or "{}")
            if not isinstance(request, dict):
                raise ValueError("The request must be a JSON object.")
            stand_in.report("__control", request)
            answer = dict(stand_in.control(request), ok=True)
            self.answer(200, json_type, json.dumps(answer))
        except (ValueError, AwsError) as error:
            self.answer(400, json_type, json.dumps({"ok": False, "error": str(error)}))


def whole_number(text):
    number = int(text)
    if number < 0:
        raise argparse.ArgumentTypeError("must be 0 or more")
    return number


def seconds(text):
    number = float(text)
    if not 0 <= number < float("inf"):
        raise argparse.ArgumentTypeError("must be 0 or more")
    return number


def main(arguments=None):
    parser = argparse.ArgumentParser(
        description="A local stand-in for AWS, with made-up data, for ssm-tui. It listens on "
        f"{HOST} only and prints one line for each request.",
        epilog="See demo/README.md for the control address that tests can use.",
    )
    parser.add_argument(
        "--port",
        type=whole_number,
        default=5201,
        help="the port to listen on (default: 5201). 0 takes any free port; the first line "
        "on standard error says which",
    )
    parser.add_argument(
        "--delay",
        type=seconds,
        default=0.0,
        metavar="SECONDS",
        help="wait this long before each answer, to see how ssm-tui shows loading",
    )
    parser.add_argument(
        "--with-denied",
        action="store_true",
        help="add a parameter and a secret that answer AccessDeniedException",
    )
    parser.add_argument(
        "--throttle",
        type=whole_number,
        default=0,
        metavar="N",
        help="answer the first N GetParameters calls with ThrottlingException",
    )
    parser.add_argument(
        "--quiet", action="store_true", help="do not print a line for each request"
    )
    options = parser.parse_args(arguments)

    try:
        server = Server((HOST, options.port), Handler)
    except (OSError, OverflowError) as error:
        print(f"Could not listen on {HOST}:{options.port}. {error}", file=sys.stderr)
        return 1
    server.stand_in = StandIn(
        delay=options.delay,
        throttle=options.throttle,
        with_denied=options.with_denied,
        quiet=options.quiet,
    )
    # demo/try.sh and the tests read the port from this line.
    print(
        f"Stand-in for AWS with made-up data, listening on http://{HOST}:{server.server_port} "
        "(Ctrl-C stops it)",
        file=sys.stderr,
        flush=True,
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
