from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast
from uuid import UUID

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.guardrail_scope import GuardrailScope
from ..models.key_credential import KeyCredential
from ..models.key_profile_type_1 import KeyProfileType1
from ..models.key_profile_type_2_type_1 import KeyProfileType2Type1
from ..models.key_profile_type_3_type_1 import KeyProfileType3Type1
from ..models.key_used_by_type_1 import KeyUsedByType1
from ..models.key_used_by_type_2_type_1 import KeyUsedByType2Type1
from ..models.key_used_by_type_3_type_1 import KeyUsedByType3Type1
from ..models.role import Role
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.connect_code import ConnectCode
    from ..models.connection import Connection
    from ..models.denial import Denial
    from ..models.grant import Grant
    from ..models.key_binding import KeyBinding
    from ..models.key_issued_admin_act import KeyIssuedAdminAct
    from ..models.key_live_connect_code_type_1 import KeyLiveConnectCodeType1
    from ..models.whoami_ref import WhoamiRef


T = TypeVar("T", bound="KeyIssued")


@_attrs_define
class KeyIssued:
    """
    Attributes:
        key_id (str):
        name (str): Unique in the key's namespace, never changed, never released (ADR-0026 d1, d10).
        role (Role):
        default_workspace_id (None | str): The key's default workspace; for an issued key, as key.issued journals it —
            the one sent, else the first grant's node, null for a zero-grant key (docs/architecture/roles-and-keys.md,
            issuance order; ADR-0025 d2). The provider-ring target when a request names no workspace (ADR-0039 d4).
        used_by (KeyUsedByType1 | KeyUsedByType2Type1 | KeyUsedByType3Type1 | None): The issuing admin's attestation;
            for an issued key, as key.issued journals it, null when none was sent (ADR-0025 d2).
        binding (KeyBinding | Unset): What a key reads through (ADR-0085 d6): tip, the promoted tip as before releases;
            latest, for each workspace the newest published, not withdrawn release whose subtree holds it; pin, a published
            label per release node, a workspace with no entry on itself or an ancestor read as latest. one_person marks a
            key an admin issued at tip while its tenant had one person (decision 4 of 2026-11-29), and reviewer_tip a key an
            admin or a reviewer of its workspace issued at tip (R1 of 2026-12-01): the server's marks and never a caller's.
            Since v0.9.0.
        linked_person (None | str | Unset): The person a tenant key's accepted link names; with issuer_person, who
            manages the key, as the admin Keys page shows Managed by (ADR-0097, amendment of 2026-12-05, S9). Since v0.9.2.
        issuer_person (None | str | Unset): The person the issuing key counted as at issuance, or the successor a re-
            link re-pointed it to (S1(b)). Since v0.9.2.
        relinked_from (None | str | Unset): The disabled person the key passed from, while that re-link is in force
            (S6). Since v0.9.2.
        paused (None | str | Unset): relink while the key authenticates nothing until its successor rotates it (S5).
            Since v0.9.2.
        principal (str | Unset):
        crew_id (None | str | Unset): The key's crew record, as key.issued journals it; null when none was named
            (ADR-0026 d8).
        user (None | Unset | WhoamiRef): The key's user root, by id and name; null for a tenant key (ADR-0044 d11).
        label (str | Unset):
        expiry (datetime.datetime | None | Unset): The instant from which the key authenticates nothing; null for a key
            that does not expire. The key's row, grants and name stay past it (ADR-0079 d1, d3).
        expired (bool | Unset): Whether the expiry has come on the server's clock; the key read serves it, the issuance
            answer does not (ADR-0079 d3; since v0.7.3).
        requests_per_minute (int | None | Unset): The key's own requests per UTC minute; null for none of its own
            (ADR-0079 d4; since v0.7.3).
        revoked_at (datetime.datetime | None | Unset):
        rotated_from (None | str | Unset): The key_id this key succeeded by rotation, if any (key.rotated links the
            two).
        grants (list[Grant] | Unset):
        public_reach (list[UUID] | Unset): The public workspaces the key reads through the flag, apart from its grants,
            a global deny applied; empty for a key whose role does not read (ADR-0098 d1, d9). Since v0.8.6.
        denials (list[Denial] | Unset):
        epoch (int | Unset):
        credential (KeyCredential | Unset): bearer: the key has a value presented as Authorization: Bearer. connection:
            a connector key with no value, reachable only through a connection at /mcp (ADR-0031 d7). session: a key the
            server holds for a person and acts with only from their web session, no value (ADR-0045 d6).
        guardrail_scope (GuardrailScope | Unset): Which applicable guardrails the key loads: workspace, the scope node's
            alone; ancestors, the node's and every ancestor's the key reads. Set at issuance, ancestors when omitted,
            journalled in key.issued; no request changes it, and any other value is request.validation, details.field
            /guardrail_scope (ADR-0037 d4; since v0.5.1).
        profile (KeyProfileType1 | KeyProfileType2Type1 | KeyProfileType3Type1 | None | Unset): The key's profile as
            key.issued journals it; null for none (ADR-0030 d8).
        live_connect_code (KeyLiveConnectCodeType1 | None | Unset): The key's one connect code that can still open a
            connection, named and never shown: its id, its expiry, and whether it outlives the ten-minute default (a
            reviewer code, ADR-0067 d3). Null when none is live and for a bearer key.
        connections (list[Connection] | Unset): A connector key's open and revoked connections in creation order, at
            most one open; an authorized one, between Connect and the token exchange, is not listed. Empty for a bearer key
            (ADR-0031 d11).
        value (str | Unset): The secret — returned exactly once, journalled as issued-without-value.
        connect_code (ConnectCode | Unset):
        admin_act (KeyIssuedAdminAct | Unset): An admin key's issuance is a widening admin act (ADR-0097 d5). state
            pending_confirmation: the value or code is shown once here, and the key authenticates nothing (auth.invalid,
            details.reason pending_confirmation) and holds no grant until a second admin person confirms the act with POST
            /v2/admin/acts/{act}/confirm; a connect code's ten minutes run from the confirmation. state effective: the
            tenant has never had two live admin persons, and the key took effect at once, marked sole_admin (ADR-0097 d10).
            Absent for a person's own issuance. Since v0.8.6.
    """

    key_id: str
    name: str
    role: Role
    default_workspace_id: None | str
    used_by: KeyUsedByType1 | KeyUsedByType2Type1 | KeyUsedByType3Type1 | None
    binding: KeyBinding | Unset = UNSET
    linked_person: None | str | Unset = UNSET
    issuer_person: None | str | Unset = UNSET
    relinked_from: None | str | Unset = UNSET
    paused: None | str | Unset = UNSET
    principal: str | Unset = UNSET
    crew_id: None | str | Unset = UNSET
    user: None | Unset | WhoamiRef = UNSET
    label: str | Unset = UNSET
    expiry: datetime.datetime | None | Unset = UNSET
    expired: bool | Unset = UNSET
    requests_per_minute: int | None | Unset = UNSET
    revoked_at: datetime.datetime | None | Unset = UNSET
    rotated_from: None | str | Unset = UNSET
    grants: list[Grant] | Unset = UNSET
    public_reach: list[UUID] | Unset = UNSET
    denials: list[Denial] | Unset = UNSET
    epoch: int | Unset = UNSET
    credential: KeyCredential | Unset = UNSET
    guardrail_scope: GuardrailScope | Unset = UNSET
    profile: (
        KeyProfileType1 | KeyProfileType2Type1 | KeyProfileType3Type1 | None | Unset
    ) = UNSET
    live_connect_code: KeyLiveConnectCodeType1 | None | Unset = UNSET
    connections: list[Connection] | Unset = UNSET
    value: str | Unset = UNSET
    connect_code: ConnectCode | Unset = UNSET
    admin_act: KeyIssuedAdminAct | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.key_live_connect_code_type_1 import KeyLiveConnectCodeType1
        from ..models.whoami_ref import WhoamiRef

        key_id = self.key_id

        name = self.name

        role = self.role.value

        default_workspace_id: None | str
        default_workspace_id = self.default_workspace_id

        used_by: None | str
        if (
            isinstance(self.used_by, KeyUsedByType1)
            or isinstance(self.used_by, KeyUsedByType2Type1)
            or isinstance(self.used_by, KeyUsedByType3Type1)
        ):
            used_by = self.used_by.value
        else:
            used_by = self.used_by

        binding: dict[str, Any] | Unset = UNSET
        if not isinstance(self.binding, Unset):
            binding = self.binding.to_dict()

        linked_person: None | str | Unset
        if isinstance(self.linked_person, Unset):
            linked_person = UNSET
        else:
            linked_person = self.linked_person

        issuer_person: None | str | Unset
        if isinstance(self.issuer_person, Unset):
            issuer_person = UNSET
        else:
            issuer_person = self.issuer_person

        relinked_from: None | str | Unset
        if isinstance(self.relinked_from, Unset):
            relinked_from = UNSET
        else:
            relinked_from = self.relinked_from

        paused: None | str | Unset
        if isinstance(self.paused, Unset):
            paused = UNSET
        else:
            paused = self.paused

        principal = self.principal

        crew_id: None | str | Unset
        if isinstance(self.crew_id, Unset):
            crew_id = UNSET
        else:
            crew_id = self.crew_id

        user: dict[str, Any] | None | Unset
        if isinstance(self.user, Unset):
            user = UNSET
        elif isinstance(self.user, WhoamiRef):
            user = self.user.to_dict()
        else:
            user = self.user

        label = self.label

        expiry: None | str | Unset
        if isinstance(self.expiry, Unset):
            expiry = UNSET
        elif isinstance(self.expiry, datetime.datetime):
            expiry = self.expiry.isoformat()
        else:
            expiry = self.expiry

        expired = self.expired

        requests_per_minute: int | None | Unset
        if isinstance(self.requests_per_minute, Unset):
            requests_per_minute = UNSET
        else:
            requests_per_minute = self.requests_per_minute

        revoked_at: None | str | Unset
        if isinstance(self.revoked_at, Unset):
            revoked_at = UNSET
        elif isinstance(self.revoked_at, datetime.datetime):
            revoked_at = self.revoked_at.isoformat()
        else:
            revoked_at = self.revoked_at

        rotated_from: None | str | Unset
        if isinstance(self.rotated_from, Unset):
            rotated_from = UNSET
        else:
            rotated_from = self.rotated_from

        grants: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.grants, Unset):
            grants = []
            for grants_item_data in self.grants:
                grants_item = grants_item_data.to_dict()
                grants.append(grants_item)

        public_reach: list[str] | Unset = UNSET
        if not isinstance(self.public_reach, Unset):
            public_reach = []
            for public_reach_item_data in self.public_reach:
                public_reach_item = str(public_reach_item_data)
                public_reach.append(public_reach_item)

        denials: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.denials, Unset):
            denials = []
            for denials_item_data in self.denials:
                denials_item = denials_item_data.to_dict()
                denials.append(denials_item)

        epoch = self.epoch

        credential: str | Unset = UNSET
        if not isinstance(self.credential, Unset):
            credential = self.credential.value

        guardrail_scope: str | Unset = UNSET
        if not isinstance(self.guardrail_scope, Unset):
            guardrail_scope = self.guardrail_scope.value

        profile: None | str | Unset
        if isinstance(self.profile, Unset):
            profile = UNSET
        elif (
            isinstance(self.profile, KeyProfileType1)
            or isinstance(self.profile, KeyProfileType2Type1)
            or isinstance(self.profile, KeyProfileType3Type1)
        ):
            profile = self.profile.value
        else:
            profile = self.profile

        live_connect_code: dict[str, Any] | None | Unset
        if isinstance(self.live_connect_code, Unset):
            live_connect_code = UNSET
        elif isinstance(self.live_connect_code, KeyLiveConnectCodeType1):
            live_connect_code = self.live_connect_code.to_dict()
        else:
            live_connect_code = self.live_connect_code

        connections: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.connections, Unset):
            connections = []
            for connections_item_data in self.connections:
                connections_item = connections_item_data.to_dict()
                connections.append(connections_item)

        value = self.value

        connect_code: dict[str, Any] | Unset = UNSET
        if not isinstance(self.connect_code, Unset):
            connect_code = self.connect_code.to_dict()

        admin_act: dict[str, Any] | Unset = UNSET
        if not isinstance(self.admin_act, Unset):
            admin_act = self.admin_act.to_dict()

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "key_id": key_id,
                "name": name,
                "role": role,
                "default_workspace_id": default_workspace_id,
                "used_by": used_by,
            }
        )
        if binding is not UNSET:
            field_dict["binding"] = binding
        if linked_person is not UNSET:
            field_dict["linked_person"] = linked_person
        if issuer_person is not UNSET:
            field_dict["issuer_person"] = issuer_person
        if relinked_from is not UNSET:
            field_dict["relinked_from"] = relinked_from
        if paused is not UNSET:
            field_dict["paused"] = paused
        if principal is not UNSET:
            field_dict["principal"] = principal
        if crew_id is not UNSET:
            field_dict["crew_id"] = crew_id
        if user is not UNSET:
            field_dict["user"] = user
        if label is not UNSET:
            field_dict["label"] = label
        if expiry is not UNSET:
            field_dict["expiry"] = expiry
        if expired is not UNSET:
            field_dict["expired"] = expired
        if requests_per_minute is not UNSET:
            field_dict["requests_per_minute"] = requests_per_minute
        if revoked_at is not UNSET:
            field_dict["revoked_at"] = revoked_at
        if rotated_from is not UNSET:
            field_dict["rotated_from"] = rotated_from
        if grants is not UNSET:
            field_dict["grants"] = grants
        if public_reach is not UNSET:
            field_dict["public_reach"] = public_reach
        if denials is not UNSET:
            field_dict["denials"] = denials
        if epoch is not UNSET:
            field_dict["epoch"] = epoch
        if credential is not UNSET:
            field_dict["credential"] = credential
        if guardrail_scope is not UNSET:
            field_dict["guardrail_scope"] = guardrail_scope
        if profile is not UNSET:
            field_dict["profile"] = profile
        if live_connect_code is not UNSET:
            field_dict["live_connect_code"] = live_connect_code
        if connections is not UNSET:
            field_dict["connections"] = connections
        if value is not UNSET:
            field_dict["value"] = value
        if connect_code is not UNSET:
            field_dict["connect_code"] = connect_code
        if admin_act is not UNSET:
            field_dict["admin_act"] = admin_act

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.connect_code import ConnectCode
        from ..models.connection import Connection
        from ..models.denial import Denial
        from ..models.grant import Grant
        from ..models.key_binding import KeyBinding
        from ..models.key_issued_admin_act import KeyIssuedAdminAct
        from ..models.key_live_connect_code_type_1 import KeyLiveConnectCodeType1
        from ..models.whoami_ref import WhoamiRef

        d = dict(src_dict)
        key_id = d.pop("key_id")

        name = d.pop("name")

        role = Role(d.pop("role"))

        def _parse_default_workspace_id(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        default_workspace_id = _parse_default_workspace_id(
            d.pop("default_workspace_id")
        )

        def _parse_used_by(
            data: object,
        ) -> KeyUsedByType1 | KeyUsedByType2Type1 | KeyUsedByType3Type1 | None:
            if data is None:
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                used_by_type_1 = KeyUsedByType1(data)

                return used_by_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            try:
                if not isinstance(data, str):
                    raise TypeError()
                used_by_type_2_type_1 = KeyUsedByType2Type1(data)

                return used_by_type_2_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            try:
                if not isinstance(data, str):
                    raise TypeError()
                used_by_type_3_type_1 = KeyUsedByType3Type1(data)

                return used_by_type_3_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(
                KeyUsedByType1 | KeyUsedByType2Type1 | KeyUsedByType3Type1 | None, data
            )

        used_by = _parse_used_by(d.pop("used_by"))

        _binding = d.pop("binding", UNSET)
        binding: KeyBinding | Unset
        if isinstance(_binding, Unset):
            binding = UNSET
        else:
            binding = KeyBinding.from_dict(_binding)

        def _parse_linked_person(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        linked_person = _parse_linked_person(d.pop("linked_person", UNSET))

        def _parse_issuer_person(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        issuer_person = _parse_issuer_person(d.pop("issuer_person", UNSET))

        def _parse_relinked_from(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        relinked_from = _parse_relinked_from(d.pop("relinked_from", UNSET))

        def _parse_paused(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        paused = _parse_paused(d.pop("paused", UNSET))

        principal = d.pop("principal", UNSET)

        def _parse_crew_id(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        crew_id = _parse_crew_id(d.pop("crew_id", UNSET))

        def _parse_user(data: object) -> None | Unset | WhoamiRef:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                user_type_0 = WhoamiRef.from_dict(data)

                return user_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | WhoamiRef, data)

        user = _parse_user(d.pop("user", UNSET))

        label = d.pop("label", UNSET)

        def _parse_expiry(data: object) -> datetime.datetime | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                expiry_type_0 = datetime.datetime.fromisoformat(data)

                return expiry_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(datetime.datetime | None | Unset, data)

        expiry = _parse_expiry(d.pop("expiry", UNSET))

        expired = d.pop("expired", UNSET)

        def _parse_requests_per_minute(data: object) -> int | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(int | None | Unset, data)

        requests_per_minute = _parse_requests_per_minute(
            d.pop("requests_per_minute", UNSET)
        )

        def _parse_revoked_at(data: object) -> datetime.datetime | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                revoked_at_type_0 = datetime.datetime.fromisoformat(data)

                return revoked_at_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(datetime.datetime | None | Unset, data)

        revoked_at = _parse_revoked_at(d.pop("revoked_at", UNSET))

        def _parse_rotated_from(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        rotated_from = _parse_rotated_from(d.pop("rotated_from", UNSET))

        _grants = d.pop("grants", UNSET)
        grants: list[Grant] | Unset = UNSET
        if _grants is not UNSET:
            grants = []
            for grants_item_data in _grants:
                grants_item = Grant.from_dict(grants_item_data)

                grants.append(grants_item)

        _public_reach = d.pop("public_reach", UNSET)
        public_reach: list[UUID] | Unset = UNSET
        if _public_reach is not UNSET:
            public_reach = []
            for public_reach_item_data in _public_reach:
                public_reach_item = UUID(public_reach_item_data)

                public_reach.append(public_reach_item)

        _denials = d.pop("denials", UNSET)
        denials: list[Denial] | Unset = UNSET
        if _denials is not UNSET:
            denials = []
            for denials_item_data in _denials:
                denials_item = Denial.from_dict(denials_item_data)

                denials.append(denials_item)

        epoch = d.pop("epoch", UNSET)

        _credential = d.pop("credential", UNSET)
        credential: KeyCredential | Unset
        if isinstance(_credential, Unset):
            credential = UNSET
        else:
            credential = KeyCredential(_credential)

        _guardrail_scope = d.pop("guardrail_scope", UNSET)
        guardrail_scope: GuardrailScope | Unset
        if isinstance(_guardrail_scope, Unset):
            guardrail_scope = UNSET
        else:
            guardrail_scope = GuardrailScope(_guardrail_scope)

        def _parse_profile(
            data: object,
        ) -> (
            KeyProfileType1 | KeyProfileType2Type1 | KeyProfileType3Type1 | None | Unset
        ):
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                profile_type_1 = KeyProfileType1(data)

                return profile_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            try:
                if not isinstance(data, str):
                    raise TypeError()
                profile_type_2_type_1 = KeyProfileType2Type1(data)

                return profile_type_2_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            try:
                if not isinstance(data, str):
                    raise TypeError()
                profile_type_3_type_1 = KeyProfileType3Type1(data)

                return profile_type_3_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(
                KeyProfileType1
                | KeyProfileType2Type1
                | KeyProfileType3Type1
                | None
                | Unset,
                data,
            )

        profile = _parse_profile(d.pop("profile", UNSET))

        def _parse_live_connect_code(
            data: object,
        ) -> KeyLiveConnectCodeType1 | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                live_connect_code_type_1 = KeyLiveConnectCodeType1.from_dict(data)

                return live_connect_code_type_1
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(KeyLiveConnectCodeType1 | None | Unset, data)

        live_connect_code = _parse_live_connect_code(d.pop("live_connect_code", UNSET))

        _connections = d.pop("connections", UNSET)
        connections: list[Connection] | Unset = UNSET
        if _connections is not UNSET:
            connections = []
            for connections_item_data in _connections:
                connections_item = Connection.from_dict(connections_item_data)

                connections.append(connections_item)

        value = d.pop("value", UNSET)

        _connect_code = d.pop("connect_code", UNSET)
        connect_code: ConnectCode | Unset
        if isinstance(_connect_code, Unset):
            connect_code = UNSET
        else:
            connect_code = ConnectCode.from_dict(_connect_code)

        _admin_act = d.pop("admin_act", UNSET)
        admin_act: KeyIssuedAdminAct | Unset
        if isinstance(_admin_act, Unset):
            admin_act = UNSET
        else:
            admin_act = KeyIssuedAdminAct.from_dict(_admin_act)

        key_issued = cls(
            key_id=key_id,
            name=name,
            role=role,
            default_workspace_id=default_workspace_id,
            used_by=used_by,
            binding=binding,
            linked_person=linked_person,
            issuer_person=issuer_person,
            relinked_from=relinked_from,
            paused=paused,
            principal=principal,
            crew_id=crew_id,
            user=user,
            label=label,
            expiry=expiry,
            expired=expired,
            requests_per_minute=requests_per_minute,
            revoked_at=revoked_at,
            rotated_from=rotated_from,
            grants=grants,
            public_reach=public_reach,
            denials=denials,
            epoch=epoch,
            credential=credential,
            guardrail_scope=guardrail_scope,
            profile=profile,
            live_connect_code=live_connect_code,
            connections=connections,
            value=value,
            connect_code=connect_code,
            admin_act=admin_act,
        )

        key_issued.additional_properties = d
        return key_issued

    @property
    def additional_keys(self) -> list[str]:
        return list(self.additional_properties.keys())

    def __getitem__(self, key: str) -> Any:
        return self.additional_properties[key]

    def __setitem__(self, key: str, value: Any) -> None:
        self.additional_properties[key] = value

    def __delitem__(self, key: str) -> None:
        del self.additional_properties[key]

    def __contains__(self, key: str) -> bool:
        return key in self.additional_properties
