// [GravitexAI] 列表里点一下就能改数字的徽章（优先级、权重）
import { useState } from 'react';
import { cn } from '../../utils/cn';

interface InlineEditBadgeProps {
    label: string;
    display: string;
    value: number;
    min: number;
    max: number;
    title?: string;
    className?: string;
    /** 只读（上号员） */
    disabled?: boolean;
    onSave: (value: number) => Promise<void>;
}

export default function InlineEditBadge({ label, display, value, min, max, title, className, disabled, onSave }: InlineEditBadgeProps) {
    const [editing, setEditing] = useState(false);
    const [draft, setDraft] = useState(String(value));
    const [saving, setSaving] = useState(false);

    const commit = async () => {
        const n = Number(draft.trim());
        if (!Number.isInteger(n) || n < min || n > max || n === value) {
            setEditing(false);
            setDraft(String(value));
            return;
        }
        setSaving(true);
        try {
            await onSave(n);
            setEditing(false);
        } finally {
            setSaving(false);
        }
    };

    if (editing) {
        return (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10px] font-bold bg-white dark:bg-base-200 border border-blue-300" onClick={e => e.stopPropagation()}>
                {label}
                <input
                    autoFocus
                    type="number"
                    min={min}
                    max={max}
                    disabled={saving}
                    className="w-10 bg-transparent outline-none text-blue-700 dark:text-blue-300"
                    value={draft}
                    onChange={e => setDraft(e.target.value)}
                    onBlur={commit}
                    onKeyDown={e => {
                        if (e.key === 'Enter') commit();
                        if (e.key === 'Escape') { setEditing(false); setDraft(String(value)); }
                    }}
                />
            </span>
        );
    }
    if (disabled) {
        return <span className={className} title={title}>{display}</span>;
    }
    return (
        <span
            role="button"
            tabIndex={0}
            className={cn('cursor-pointer hover:ring-1 hover:ring-blue-300', className)}
            title={`${title ? `${title}\n` : ''}点击直接修改（${min}～${max}）`}
            onClick={e => { e.stopPropagation(); setDraft(String(value)); setEditing(true); }}
        >
            {display}
        </span>
    );
}
