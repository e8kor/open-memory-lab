from __future__ import annotations

import datetime
from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, Self, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field

from ..models.workspace_mode import WorkspaceMode
from ..models.workspace_status import WorkspaceStatus
from ..models.workspace_view_my_effective_verbs_item import (
    WorkspaceViewMyEffectiveVerbsItem,
)
from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.brief import Brief
    from ..models.crew import Crew
    from ..models.public_flag import PublicFlag
    from ..models.review_policy import ReviewPolicy
    from ..models.transition import Transition
    from ..models.whoami_ref import WhoamiRef
    from ..models.workspace_view_approved_by_kind import WorkspaceViewApprovedByKind
    from ..models.workspace_view_children_item import WorkspaceViewChildrenItem
    from ..models.workspace_view_edges_item import WorkspaceViewEdgesItem
    from ..models.workspace_view_federation import WorkspaceViewFederation


T = TypeVar("T", bound="WorkspaceView")


@_attrs_define
class WorkspaceView:
    """One node with the calling key's view of it; every value below is relative to that key, and children outside read
    access are absent (ADR-0025 d14).

        Attributes:
            id (str):
            name (str): Unique in the tenant and never changed; universe for the root (ADR-0026 d1, d6).
            parent_id (None | str): Null only for the tenant universe root.
            path (str): Derived ltree path, the names from universe joined with "."; never the grant target, and never
                accepted as a reference.
            status (WorkspaceStatus):
            stale_versions (int): The promoted served tips on this node whose latest source check found the source changed
                or removed (ADR-0057 d5, d17); 0 for an admin key, which reads no claim. oml doctor reports it for the key's
                default workspace.
            approved_by_kind (WorkspaceViewApprovedByKind): The approved claims on this node alone, not its subtree, by
                kind: a claim counts once when its tip is promoted and is not a retirement, so a replaced version or a held
                successor adds nothing. Only kinds with at least one approved claim are named (ADR-0082 d8 item 7, d10). Since
                v0.8.3.
            children (list[WorkspaceViewChildrenItem]): The readable immediate children, ordered by path_leaf ascending in
                byte order, then id; a child's path_leaf is its name.
            edges (list[WorkspaceViewEdgesItem]): The workspace edges touching the node whose other endpoint the key can
                read, in either direction, ordered by edge_id ascending; edge_id is the id the events tail reports.
            my_effective_verbs (list[WorkspaceViewMyEffectiveVerbsItem]): The effective-verbs table of
                docs/architecture/roles-and-keys.md, unioned over the grant roles effective on the node and listed in table
                order (the reader, submitter and reviewer rows, each left to right) without duplicates; the access conferred,
                not what this server build serves.
            permission_epoch (int): The calling key's permission epoch as declared in docs/architecture/workspaces.md
                (ADR-0025 d14).
            policy (ReviewPolicy): The review policy in force, the one a transition's policy_snapshot records (ADR-0009 d3).
            pending_transitions (list[Transition]): The node's live proposals in proposal order, the pending rows whose from
                is the node's status (ADR-0039 d9; ADR-0046 d3).
            brief (Brief): The workspace's ratified brief as this key reads it, in ratification order, cut by
                brief.max_tokens; empty for an admin key (ADR-0046 d8, d9). A latest or pinned key reads each member through its
                binding, as recall does: from a released workspace the version of the member's claim its release serves, an
                admin fix overlaid, and nothing where the release holds none; from an open workspace with no published release
                the promoted tip, each item marked binding_fallback: tip (ADR-0085 d6, D2). Since v0.9.0.
            crew (Crew | None | Unset): The crew record the workspace names, or null.
            user_root (bool | Unset): Whether the node is a user root, universe.<user>, which only the issuance of the first
                key naming its user creates (ADR-0044 d1, d11).
            mode (WorkspaceMode | Unset): in_progress when a person's key put the node in progress: readers inside recall
                unreviewed memories, labelled, and nothing inside reaches a read from outside until the commit (ADR-0030 d1,
                d2).
            public (PublicFlag | Unset): Whether every reader, contributor and reviewer key of the tenant reads the node's
                approved items without a grant, and every default recall searches it (ADR-0098 d1, d3, d9). It covers the node
                alone. Since v0.8.6.
            created_at (datetime.datetime | Unset):
            in_progress_root (None | Unset | WhoamiRef): The in-progress workspace this node lies inside, itself for a root,
                by id and name; null outside every in-progress subtree (ADR-0030 d13).
            federation (WorkspaceViewFederation | Unset): The node's federation field (ADR-0072 d5).
    """

    id: str
    name: str
    parent_id: None | str
    path: str
    status: WorkspaceStatus
    stale_versions: int
    approved_by_kind: WorkspaceViewApprovedByKind
    children: list[WorkspaceViewChildrenItem]
    edges: list[WorkspaceViewEdgesItem]
    my_effective_verbs: list[WorkspaceViewMyEffectiveVerbsItem]
    permission_epoch: int
    policy: ReviewPolicy
    pending_transitions: list[Transition]
    brief: Brief
    crew: Crew | None | Unset = UNSET
    user_root: bool | Unset = UNSET
    mode: WorkspaceMode | Unset = UNSET
    public: PublicFlag | Unset = UNSET
    created_at: datetime.datetime | Unset = UNSET
    in_progress_root: None | Unset | WhoamiRef = UNSET
    federation: WorkspaceViewFederation | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.crew import Crew
        from ..models.whoami_ref import WhoamiRef

        id = self.id

        name = self.name

        parent_id: None | str
        parent_id = self.parent_id

        path = self.path

        status = self.status.value

        stale_versions = self.stale_versions

        approved_by_kind = self.approved_by_kind.to_dict()

        children = []
        for children_item_data in self.children:
            children_item = children_item_data.to_dict()
            children.append(children_item)

        edges = []
        for edges_item_data in self.edges:
            edges_item = edges_item_data.to_dict()
            edges.append(edges_item)

        my_effective_verbs = []
        for my_effective_verbs_item_data in self.my_effective_verbs:
            my_effective_verbs_item = my_effective_verbs_item_data.value
            my_effective_verbs.append(my_effective_verbs_item)

        permission_epoch = self.permission_epoch

        policy = self.policy.to_dict()

        pending_transitions = []
        for pending_transitions_item_data in self.pending_transitions:
            pending_transitions_item = pending_transitions_item_data.to_dict()
            pending_transitions.append(pending_transitions_item)

        brief = self.brief.to_dict()

        crew: dict[str, Any] | None | Unset
        if isinstance(self.crew, Unset):
            crew = UNSET
        elif isinstance(self.crew, Crew):
            crew = self.crew.to_dict()
        else:
            crew = self.crew

        user_root = self.user_root

        mode: str | Unset = UNSET
        if not isinstance(self.mode, Unset):
            mode = self.mode.value

        public: dict[str, Any] | Unset = UNSET
        if not isinstance(self.public, Unset):
            public = self.public.to_dict()

        created_at: str | Unset = UNSET
        if not isinstance(self.created_at, Unset):
            created_at = self.created_at.isoformat()

        in_progress_root: dict[str, Any] | None | Unset
        if isinstance(self.in_progress_root, Unset):
            in_progress_root = UNSET
        elif isinstance(self.in_progress_root, WhoamiRef):
            in_progress_root = self.in_progress_root.to_dict()
        else:
            in_progress_root = self.in_progress_root

        federation: dict[str, Any] | Unset = UNSET
        if not isinstance(self.federation, Unset):
            federation = self.federation.to_dict()

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "id": id,
                "name": name,
                "parent_id": parent_id,
                "path": path,
                "status": status,
                "stale_versions": stale_versions,
                "approved_by_kind": approved_by_kind,
                "children": children,
                "edges": edges,
                "my_effective_verbs": my_effective_verbs,
                "permission_epoch": permission_epoch,
                "policy": policy,
                "pending_transitions": pending_transitions,
                "brief": brief,
            }
        )
        if crew is not UNSET:
            field_dict["crew"] = crew
        if user_root is not UNSET:
            field_dict["user_root"] = user_root
        if mode is not UNSET:
            field_dict["mode"] = mode
        if public is not UNSET:
            field_dict["public"] = public
        if created_at is not UNSET:
            field_dict["created_at"] = created_at
        if in_progress_root is not UNSET:
            field_dict["in_progress_root"] = in_progress_root
        if federation is not UNSET:
            field_dict["federation"] = federation

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.brief import Brief
        from ..models.crew import Crew
        from ..models.public_flag import PublicFlag
        from ..models.review_policy import ReviewPolicy
        from ..models.transition import Transition
        from ..models.whoami_ref import WhoamiRef
        from ..models.workspace_view_approved_by_kind import WorkspaceViewApprovedByKind
        from ..models.workspace_view_children_item import WorkspaceViewChildrenItem
        from ..models.workspace_view_edges_item import WorkspaceViewEdgesItem
        from ..models.workspace_view_federation import WorkspaceViewFederation

        d = dict(src_dict)
        id = d.pop("id")

        name = d.pop("name")

        def _parse_parent_id(data: object) -> None | str:
            if data is None:
                return data
            return cast(None | str, data)

        parent_id = _parse_parent_id(d.pop("parent_id"))

        path = d.pop("path")

        status = WorkspaceStatus(d.pop("status"))

        stale_versions = d.pop("stale_versions")

        approved_by_kind = WorkspaceViewApprovedByKind.from_dict(
            d.pop("approved_by_kind")
        )

        children = []
        _children = d.pop("children")
        for children_item_data in _children:
            children_item = WorkspaceViewChildrenItem.from_dict(children_item_data)

            children.append(children_item)

        edges = []
        _edges = d.pop("edges")
        for edges_item_data in _edges:
            edges_item = WorkspaceViewEdgesItem.from_dict(edges_item_data)

            edges.append(edges_item)

        my_effective_verbs = []
        _my_effective_verbs = d.pop("my_effective_verbs")
        for my_effective_verbs_item_data in _my_effective_verbs:
            my_effective_verbs_item = WorkspaceViewMyEffectiveVerbsItem(
                my_effective_verbs_item_data
            )

            my_effective_verbs.append(my_effective_verbs_item)

        permission_epoch = d.pop("permission_epoch")

        policy = ReviewPolicy.from_dict(d.pop("policy"))

        pending_transitions = []
        _pending_transitions = d.pop("pending_transitions")
        for pending_transitions_item_data in _pending_transitions:
            pending_transitions_item = Transition.from_dict(
                pending_transitions_item_data
            )

            pending_transitions.append(pending_transitions_item)

        brief = Brief.from_dict(d.pop("brief"))

        def _parse_crew(data: object) -> Crew | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                crew_type_0 = Crew.from_dict(data)

                return crew_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(Crew | None | Unset, data)

        crew = _parse_crew(d.pop("crew", UNSET))

        user_root = d.pop("user_root", UNSET)

        _mode = d.pop("mode", UNSET)
        mode: WorkspaceMode | Unset
        if isinstance(_mode, Unset):
            mode = UNSET
        else:
            mode = WorkspaceMode(_mode)

        _public = d.pop("public", UNSET)
        public: PublicFlag | Unset
        if isinstance(_public, Unset):
            public = UNSET
        else:
            public = PublicFlag.from_dict(_public)

        _created_at = d.pop("created_at", UNSET)
        created_at: datetime.datetime | Unset
        if isinstance(_created_at, Unset):
            created_at = UNSET
        else:
            created_at = datetime.datetime.fromisoformat(_created_at)

        def _parse_in_progress_root(data: object) -> None | Unset | WhoamiRef:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                in_progress_root_type_0 = WhoamiRef.from_dict(data)

                return in_progress_root_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | WhoamiRef, data)

        in_progress_root = _parse_in_progress_root(d.pop("in_progress_root", UNSET))

        _federation = d.pop("federation", UNSET)
        federation: WorkspaceViewFederation | Unset
        if isinstance(_federation, Unset):
            federation = UNSET
        else:
            federation = WorkspaceViewFederation.from_dict(_federation)

        workspace_view = cls(
            id=id,
            name=name,
            parent_id=parent_id,
            path=path,
            status=status,
            stale_versions=stale_versions,
            approved_by_kind=approved_by_kind,
            children=children,
            edges=edges,
            my_effective_verbs=my_effective_verbs,
            permission_epoch=permission_epoch,
            policy=policy,
            pending_transitions=pending_transitions,
            brief=brief,
            crew=crew,
            user_root=user_root,
            mode=mode,
            public=public,
            created_at=created_at,
            in_progress_root=in_progress_root,
            federation=federation,
        )

        workspace_view.additional_properties = d
        return workspace_view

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
