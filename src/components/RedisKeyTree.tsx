import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, Folder, FolderOpen, Key } from "lucide-react";
import type { TableInfo } from "../services/backend";

interface Props {
  items: TableInfo[];
  activeKey: string | null;
  onSelect: (key: string) => void;
}

interface TreeNode {
  name: string;
  path: string;
  children: Map<string, TreeNode>;
  leaf?: TableInfo;
  count: number;
}

function buildKeyTree(items: TableInfo[]): TreeNode {
  const root: TreeNode = { name: "", path: "", children: new Map(), count: 0 };
  for (const item of items) {
    const parts = item.name.split(":");
    let cur = root;
    cur.count += 1;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const isLast = i === parts.length - 1;
      const segKey = isLast ? `__leaf__:${part}` : `__dir__:${part}`;
      const path = cur.path ? `${cur.path}:${part}` : part;
      let child = cur.children.get(segKey);
      if (!child) {
        child = { name: part, path, children: new Map(), count: 0 };
        cur.children.set(segKey, child);
      }
      child.count += 1;
      if (isLast) {
        child.leaf = item;
      }
      cur = child;
    }
  }
  return root;
}

export default function RedisKeyTree({ items, activeKey, onSelect }: Props) {
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const root = useMemo(() => buildKeyTree(items), [items]);

  function toggle(path: string) {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  function renderNode(node: TreeNode, depth: number) {
    const entries = Array.from(node.children.values()).sort((a, b) => {
      const aDir = !a.leaf;
      const bDir = !b.leaf;
      if (aDir !== bDir) return aDir ? -1 : 1;
      return a.name.localeCompare(b.name);
    });

    return entries.map((child) => {
      if (child.leaf) {
        const keyType = child.leaf.tableType.replace(/^redis:/, "");
        return (
          <button
            key={`leaf:${child.leaf.name}`}
            className={`schema-item ${activeKey === child.leaf.name ? "active" : ""}`}
            style={{ paddingLeft: 10 + depth * 14 }}
            title={`${child.leaf.name} (${keyType})`}
            onClick={() => onSelect(child.leaf!.name)}
          >
            <Key size={12} />
            <span className="schema-name">{child.name}</span>
            <span className="redis-type-tag">{keyType}</span>
          </button>
        );
      }

      const isOpen = expanded.has(child.path);
      return (
        <div key={`dir:${child.path}`}>
          <button
            className="schema-item redis-ns-item"
            style={{ paddingLeft: 8 + depth * 14 }}
            onClick={() => toggle(child.path)}
          >
            {isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
            {isOpen ? <FolderOpen size={13} /> : <Folder size={13} />}
            <span className="schema-name">{child.name}</span>
            <span className="sidebar-count">{child.count}</span>
          </button>
          {isOpen && renderNode(child, depth + 1)}
        </div>
      );
    });
  }

  return <>{renderNode(root, 0)}</>;
}
