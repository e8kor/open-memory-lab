from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define

from ..models.guardrail_scope import GuardrailScope
from ..models.key_issue_request_profile import KeyIssueRequestProfile
from ..models.key_issue_request_used_by import KeyIssueRequestUsedBy
from ..models.role import Role
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.grant_request import GrantRequest
    from ..models.key_binding import KeyBinding
    from ..models.new_workspace_request import NewWorkspaceRequest


T = TypeVar("T", bound="KeyIssueRequest")


@_attrs_define
class KeyIssueRequest:
    """
    Attributes:
        role (Role):
        name (str): A new name, in a creation body: the creation grammar. A lowercase RFC 1035 label, 1-63 characters,
            that is not in the id form, not 32 hexadecimal digits and not the derived form, which only rows that predate
            names hold; a creation that sends that form is request.validation. Unique in its namespace, immutable, never
            released; compared byte for byte, never lowercased (docs/api/http-api.md, Names and ids; ADR-0026 d1, d2).
            References use NameRef.
        binding (KeyBinding | Unset): What a key reads through (ADR-0085 d6): tip, the promoted tip as before releases;
            latest, for each workspace the newest published, not withdrawn release whose subtree holds it; pin, a published
            label per release node, a workspace with no entry on itself or an ancestor read as latest. one_person marks a
            key an admin issued at tip while its tenant had one person (decision 4 of 2026-11-29), and reviewer_tip a key an
            admin or a reviewer of its workspace issued at tip (R1 of 2026-12-01): the server's marks and never a caller's.
            Since v0.9.0.
        grants (list[GrantRequest] | Unset): Taken exactly as sent, except that a user key other than a submitter key
            also gets a reader grant on the universe node alone (ADR-0025 d2; ADR-0044 d3; a submitter recalls nothing,
            ADR-0093 d2). The CLI's reader grant beside a contributor key's submitter grant is sent here like any other
            (ADR-0028 d2; ADR-0093 d6). A contributor key without a reader or a submitter grant is request.validation,
            details.field /grants, details.reason contributor_grants, and nothing is journalled; the server adds no grant
            (ADR-0093 d2).
        user (str | Unset): A new name, in a creation body: the creation grammar. A lowercase RFC 1035 label, 1-63
            characters, that is not in the id form, not 32 hexadecimal digits and not the derived form, which only rows that
            predate names hold; a creation that sends that form is request.validation. Unique in its namespace, immutable,
            never released; compared byte for byte, never lowercased (docs/api/http-api.md, Names and ids; ADR-0026 d1, d2).
            References use NameRef.
        default_workspace (str | Unset): A workspace, by its node id, its name or its qualified name. Resolved server-
            side before any check that reads state; an unknown name answers exactly what an unknown id answers. A user key
            resolves a bare name in its own user root's namespace, plus universe and its root's name; every other key in the
            shared namespace (ADR-0044 d5). A derived path, a value of three or more labels or one whose first label is
            universe, is neither, and is refused (request.validation).
        used_by (KeyIssueRequestUsedBy | Unset): The issuing admin's journalled attestation (ADR-0021); never verified
            as fact.
        crew (str | Unset): A crew record, by its id or its name, resolved server-side like every reference (ADR-0026
            d4).
        label (str | Unset): A free-text note; unique nowhere.
        principal (str | Unset): Who acts — the attribution identity, shared across one identity's keys; free text.
        guardrail_scope (GuardrailScope | Unset): Which applicable guardrails the key loads: workspace, the scope node's
            alone; ancestors, the node's and every ancestor's the key reads. Set at issuance, ancestors when omitted,
            journalled in key.issued; no request changes it, and any other value is request.validation, details.field
            /guardrail_scope (ADR-0037 d4; since v0.5.1).
        profile (KeyIssueRequestProfile | Unset): curator: a reviewer key used by an agent that may reject, propose
            retirements and summaries, and flag contradictions inside an in-progress workspace only, and never approves; any
            other role or used_by is request.validation, details.field /profile (ADR-0030 d8, d9).
        timebox (bool | Unset): A time box (ADR-0097 d13): an admin person's issuance that takes effect at once in any
            tenant, for a reader, submitter or contributor key whose grants are reader and submitter grants in shared
            workspaces, never into a user root or an in-progress subtree, with an expiry no more than 24 hours away that
            everything issued under it inherits. It requires reason, and is an issue_key admin act marked timebox, which a
            second admin person settles afterwards with confirmAdminAct or declineAdminAct (a decline revokes the key). One
            open box per admin person per workspace, and one renewal while the first is unsettled; refused while an act
            against an admin is open or a freeze holds. Each refusal is request.validation with details.field /timebox and
            details.reason not_admin_person, shape, not_shared, until, open, renewals_exhausted or against_admin_open. Since
            v0.8.6. Default: False.
        connect_code (bool | Unset): Issue a connector key (ADR-0031 d7): no bearer value is minted, and the 201 carries
            connect_code in place of value. Refused with 422 oauth.connect_refused for an admin or operator role (role),
            used_by service (used_by_service), or a deployment without oauth.issuer (not_configured). Default: False.
        expiry (datetime.datetime | Unset): The instant from which the key authenticates nothing: RFC 3339 with its
            offset, later than the server's clock. Omitted, the key does not expire. A connector key's expiry is its
            connection's. Refused for role admin (ADR-0079 d1, d2; since v0.7.3).
        requests_per_minute (int | Unset): The requests the key may make in one UTC minute, its own rate beside any
            quota of its account; the request past it is 429 limit.rate. Omitted, the key has none of its own. Refused for
            role admin (ADR-0079 d1, d4; since v0.7.3).
        reason (str | Unset): The issuing admin's reason, scanned as a verdict's reason and journalled in the issuance's
            admin.act. Required when the issuance waits on a second admin person: request.validation with details.field
            /reason and details.reason required; a missing one on an issuance that takes effect at once under sole_admin is
            journalled as null (ADR-0097 d26). Since v0.8.6.
        create_workspaces (list[NewWorkspaceRequest] | Unset): Workspaces the issuance creates in the same act, each
            journalled as workspace.create before key.issued and granted to the key by its role's default grants over the
            subtree: a contributor reader and submitter, a submitter submitter, a reader reader, a reviewer reviewer. The
            creations, the key and its grants commit together or not at all. An admin key creates anywhere, a person's web
            session inside the own root; an operator key creates none (access.verb_ceiling). When the issuance waits on a
            second admin person nothing is created until the confirmation, which creates the workspaces, writes the grants
            and names the act in one commit; a name taken by then answers 409 name.taken, applies nothing, and the act waits
            until it is declined or expires. A pending key whose default would be a workspace the act creates is issued with
            no default. A creation below a user root counts on that account's workspaces meter. At most 16 per issuance,
            else request.validation with details.field /create_workspaces and details.reason too_many (ADR-0097 d30). Since
            v0.8.6.
    """

    role: Role
    name: str
    binding: KeyBinding | Unset = UNSET
    grants: list[GrantRequest] | Unset = UNSET
    user: str | Unset = UNSET
    default_workspace: str | Unset = UNSET
    used_by: KeyIssueRequestUsedBy | Unset = UNSET
    crew: str | Unset = UNSET
    label: str | Unset = UNSET
    principal: str | Unset = UNSET
    guardrail_scope: GuardrailScope | Unset = UNSET
    profile: KeyIssueRequestProfile | Unset = UNSET
    timebox: bool | Unset = False
    connect_code: bool | Unset = False
    expiry: datetime.datetime | Unset = UNSET
    requests_per_minute: int | Unset = UNSET
    reason: str | Unset = UNSET
    create_workspaces: list[NewWorkspaceRequest] | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        role = self.role.value

        name = self.name

        binding: dict[str, Any] | Unset = UNSET
        if not isinstance(self.binding, Unset):
            binding = self.binding.to_dict()

        grants: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.grants, Unset):
            grants = []
            for grants_item_data in self.grants:
                grants_item = grants_item_data.to_dict()
                grants.append(grants_item)

        user = self.user

        default_workspace: str | Unset
        if isinstance(self.default_workspace, Unset):
            default_workspace = UNSET
        else:
            default_workspace = self.default_workspace

        used_by: str | Unset = UNSET
        if not isinstance(self.used_by, Unset):
            used_by = self.used_by.value

        crew: str | Unset
        if isinstance(self.crew, Unset):
            crew = UNSET
        else:
            crew = self.crew

        label = self.label

        principal = self.principal

        guardrail_scope: str | Unset = UNSET
        if not isinstance(self.guardrail_scope, Unset):
            guardrail_scope = self.guardrail_scope.value

        profile: str | Unset = UNSET
        if not isinstance(self.profile, Unset):
            profile = self.profile.value

        timebox = self.timebox

        connect_code = self.connect_code

        expiry: str | Unset = UNSET
        if not isinstance(self.expiry, Unset):
            expiry = self.expiry.isoformat()

        requests_per_minute = self.requests_per_minute

        reason = self.reason

        create_workspaces: list[dict[str, Any]] | Unset = UNSET
        if not isinstance(self.create_workspaces, Unset):
            create_workspaces = []
            for create_workspaces_item_data in self.create_workspaces:
                create_workspaces_item = create_workspaces_item_data.to_dict()
                create_workspaces.append(create_workspaces_item)

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "role": role,
                "name": name,
            }
        )
        if binding is not UNSET:
            field_dict["binding"] = binding
        if grants is not UNSET:
            field_dict["grants"] = grants
        if user is not UNSET:
            field_dict["user"] = user
        if default_workspace is not UNSET:
            field_dict["default_workspace"] = default_workspace
        if used_by is not UNSET:
            field_dict["used_by"] = used_by
        if crew is not UNSET:
            field_dict["crew"] = crew
        if label is not UNSET:
            field_dict["label"] = label
        if principal is not UNSET:
            field_dict["principal"] = principal
        if guardrail_scope is not UNSET:
            field_dict["guardrail_scope"] = guardrail_scope
        if profile is not UNSET:
            field_dict["profile"] = profile
        if timebox is not UNSET:
            field_dict["timebox"] = timebox
        if connect_code is not UNSET:
            field_dict["connect_code"] = connect_code
        if expiry is not UNSET:
            field_dict["expiry"] = expiry
        if requests_per_minute is not UNSET:
            field_dict["requests_per_minute"] = requests_per_minute
        if reason is not UNSET:
            field_dict["reason"] = reason
        if create_workspaces is not UNSET:
            field_dict["create_workspaces"] = create_workspaces

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.grant_request import GrantRequest
        from ..models.key_binding import KeyBinding
        from ..models.new_workspace_request import NewWorkspaceRequest

        d = dict(src_dict)
        role = Role(d.pop("role"))

        name = d.pop("name")

        _binding = d.pop("binding", UNSET)
        binding: KeyBinding | Unset
        if isinstance(_binding, Unset):
            binding = UNSET
        else:
            binding = KeyBinding.from_dict(_binding)

        _grants = d.pop("grants", UNSET)
        grants: list[GrantRequest] | Unset = UNSET
        if _grants is not UNSET:
            grants = []
            for grants_item_data in _grants:
                grants_item = GrantRequest.from_dict(grants_item_data)

                grants.append(grants_item)

        user = d.pop("user", UNSET)

        def _parse_default_workspace(data: object) -> str | Unset:
            if isinstance(data, Unset):
                return data
            return cast(str | Unset, data)

        default_workspace = _parse_default_workspace(d.pop("default_workspace", UNSET))

        _used_by = d.pop("used_by", UNSET)
        used_by: KeyIssueRequestUsedBy | Unset
        if isinstance(_used_by, Unset):
            used_by = UNSET
        else:
            used_by = KeyIssueRequestUsedBy(_used_by)

        def _parse_crew(data: object) -> str | Unset:
            if isinstance(data, Unset):
                return data
            return cast(str | Unset, data)

        crew = _parse_crew(d.pop("crew", UNSET))

        label = d.pop("label", UNSET)

        principal = d.pop("principal", UNSET)

        _guardrail_scope = d.pop("guardrail_scope", UNSET)
        guardrail_scope: GuardrailScope | Unset
        if isinstance(_guardrail_scope, Unset):
            guardrail_scope = UNSET
        else:
            guardrail_scope = GuardrailScope(_guardrail_scope)

        _profile = d.pop("profile", UNSET)
        profile: KeyIssueRequestProfile | Unset
        if isinstance(_profile, Unset):
            profile = UNSET
        else:
            profile = KeyIssueRequestProfile(_profile)

        timebox = d.pop("timebox", UNSET)

        connect_code = d.pop("connect_code", UNSET)

        _expiry = d.pop("expiry", UNSET)
        expiry: datetime.datetime | Unset
        if isinstance(_expiry, Unset):
            expiry = UNSET
        else:
            expiry = datetime.datetime.fromisoformat(_expiry)

        requests_per_minute = d.pop("requests_per_minute", UNSET)

        reason = d.pop("reason", UNSET)

        _create_workspaces = d.pop("create_workspaces", UNSET)
        create_workspaces: list[NewWorkspaceRequest] | Unset = UNSET
        if _create_workspaces is not UNSET:
            create_workspaces = []
            for create_workspaces_item_data in _create_workspaces:
                create_workspaces_item = NewWorkspaceRequest.from_dict(
                    create_workspaces_item_data
                )

                create_workspaces.append(create_workspaces_item)

        key_issue_request = cls(
            role=role,
            name=name,
            binding=binding,
            grants=grants,
            user=user,
            default_workspace=default_workspace,
            used_by=used_by,
            crew=crew,
            label=label,
            principal=principal,
            guardrail_scope=guardrail_scope,
            profile=profile,
            timebox=timebox,
            connect_code=connect_code,
            expiry=expiry,
            requests_per_minute=requests_per_minute,
            reason=reason,
            create_workspaces=create_workspaces,
        )

        return key_issue_request
