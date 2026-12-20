// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * ImportMastersDialog — CAL-FR-13 (spec 068): pick master files with the
 * native dialog, preview each file's headers and library match (New / New
 * version / Duplicate / not imported), then confirm the import.
 *
 * The preview writes nothing; confirm re-reads and re-matches in the backend,
 * so the result list is authoritative.
 */

import { useCallback, useEffect, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Modal } from '@/components';
import { Banner, Btn, Table } from '@/ui';
import type { TableColumn, TableRow } from '@/ui';
import { commands } from '@/bindings/library-index';
import type { CalibrationMaster_Serialize as CalibrationMaster } from '@/bindings/index';
import type {
  MasterImportOutcome,
  MasterImportPick,
  MasterImportResult,
  MasterImportRow,
} from '@/bindings/library-index';
import { unwrap } from '@/api/ipc';
import { queryKeys } from '@/data/queryKeys';
import { errMessage } from '@/lib/errors';
import { m } from '@/lib/i18n';
import { selectBase } from '@/styles/select.css';

type Phase = 'idle' | 'previewing' | 'preview' | 'confirming' | 'done';

interface ImportMastersDialogProps {
  open: boolean;
  onClose: () => void;
  /** Library masters, to name the master a New version row extends. */
  masters: CalibrationMaster[];
}

const isImportable = (r: MasterImportRow) =>
  r.status.status === 'new' || r.status.status === 'new_version';

export function ImportMastersDialog({
  open,
  onClose,
  masters,
}: ImportMastersDialogProps) {
  const queryClient = useQueryClient();
  const [phase, setPhase] = useState<Phase>('idle');
  const [picks, setPicks] = useState<MasterImportPick[]>([]);
  const [rows, setRows] = useState<MasterImportRow[]>([]);
  const [skipped, setSkipped] = useState<Set<number>>(new Set());
  const [locationId, setLocationId] = useState('');
  const [results, setResults] = useState<MasterImportResult[]>([]);
  const [error, setError] = useState<string | undefined>();

  const { data: locations } = useQuery({
    queryKey: ['library', 'locations', 'calibration-import'],
    queryFn: async () => unwrap(await commands.libraryListLocations()),
    enabled: open,
  });
  const calibrationLocations = (locations ?? []).filter(
    (l) =>
      l.location.role === 'calibration' && l.location.lifecycle === 'active',
  );

  useEffect(() => {
    if (locationId === '' && calibrationLocations.length > 0) {
      setLocationId(calibrationLocations[0].location.id);
    }
  }, [calibrationLocations, locationId]);

  const reset = useCallback(() => {
    setPhase('idle');
    setPicks([]);
    setRows([]);
    setSkipped(new Set());
    setResults([]);
    setError(undefined);
  }, []);

  const close = () => {
    reset();
    onClose();
  };

  // `freshBatch` is true for a new pick: row indices then refer to different
  // files, so the unticked set must not carry over. A camera re-preview keeps
  // the same files and indices, so it keeps the selection.
  const preview = useCallback(
    async (next: MasterImportPick[], freshBatch = false) => {
      setPhase('previewing');
      setError(undefined);
      try {
        const r = unwrap(await commands.calibrationImportMastersPreview(next));
        setPicks(next);
        setRows(r);
        if (freshBatch) setSkipped(new Set());
        setPhase('preview');
      } catch (e) {
        setError(errMessage(e));
        setPhase(next.length > 0 ? 'preview' : 'idle');
      }
    },
    [],
  );

  const pickFiles = async () => {
    setError(undefined);
    try {
      const paths = unwrap(await commands.calibrationImportMastersPick());
      // An empty list is a cancel.
      if (paths.length === 0) return;
      await preview(
        paths.map((path) => ({ path, cameraId: null })),
        true,
      );
    } catch (e) {
      setError(errMessage(e));
    }
  };

  const chooseCamera = (index: number, cameraId: string) => {
    const next = picks.map((p, i) =>
      i === index ? { ...p, cameraId: cameraId === '' ? null : cameraId } : p,
    );
    void preview(next);
  };

  const toggle = (index: number) =>
    setSkipped((prev) => {
      const next = new Set(prev);
      if (next.has(index)) next.delete(index);
      else next.add(index);
      return next;
    });

  const selected = rows
    .map((r, i) => ({ r, i }))
    .filter(({ r, i }) => isImportable(r) && !skipped.has(i));
  const needsCamera = selected.some(({ r }) => r.chooseCamera.length > 0);

  const confirm = async () => {
    setPhase('confirming');
    setError(undefined);
    try {
      const res = unwrap(
        await commands.calibrationImportMastersConfirm(
          locationId,
          selected.map(({ i }) => picks[i]),
        ),
      );
      setResults(res);
      setPhase('done');
      await queryClient.invalidateQueries({
        queryKey: queryKeys.calibration.masters(),
      });
    } catch (e) {
      setError(errMessage(e));
      setPhase('preview');
    }
  };

  const masterLabel = (id: string) => {
    const found = masters.find((mm) => mm.id === id);
    if (!found) return id;
    return [found.kind, found.fingerprint?.camera].filter(Boolean).join(' · ');
  };

  const statusLabel = (r: MasterImportRow): string => {
    switch (r.status.status) {
      case 'new':
        return m.calibration_import_status_new();
      case 'new_version':
        return m.calibration_import_status_new_version({
          master: masterLabel(r.status.masterId),
        });
      case 'duplicate':
        return m.calibration_import_status_duplicate();
      case 'not_master':
        return m.calibration_import_status_not_master({
          reason: notMasterReason(r.status.reason),
        });
      case 'unreadable':
        return m.calibration_import_status_unreadable({
          message: r.status.message,
        });
    }
  };

  const dash = '—';
  const columns: TableColumn[] = [
    { key: 'use', label: '' },
    { key: 'file', label: m.calibration_import_col_file() },
    { key: 'kind', label: m.calibration_import_col_kind() },
    { key: 'camera', label: m.calibration_import_col_camera() },
    { key: 'gainOffset', label: m.calibration_import_col_gain_offset() },
    { key: 'temp', label: m.calibration_import_col_temperature() },
    { key: 'exposure', label: m.calibration_import_col_exposure() },
    { key: 'match', label: m.calibration_import_col_match() },
  ];
  const tableRows: TableRow[] = rows.map((r, i) => ({
    _testid: `import-masters-row-${i}`,
    use: isImportable(r) ? (
      <input
        type="checkbox"
        checked={!skipped.has(i)}
        onChange={() => toggle(i)}
        aria-label={m.calibration_import_select_aria({ name: r.fileName })}
      />
    ) : null,
    file: r.fileName,
    kind: r.kind ?? dash,
    camera:
      r.chooseCamera.length > 0 ? (
        <select
          className={selectBase}
          value={picks[i]?.cameraId ?? ''}
          onChange={(e) => chooseCamera(i, e.target.value)}
          aria-label={m.calibration_import_choose_camera_aria({
            name: r.fileName,
          })}
        >
          <option value="">{m.calibration_import_choose_camera()}</option>
          {r.chooseCamera.map((c) => (
            <option key={c.cameraId} value={c.cameraId}>
              {c.name}
            </option>
          ))}
        </select>
      ) : (
        (r.camera ?? dash)
      ),
    gainOffset:
      r.gain != null || r.offset != null
        ? `${r.gain ?? dash} / ${r.offset ?? dash}`
        : dash,
    temp: r.setTemperatureC != null ? `${r.setTemperatureC} °C` : dash,
    exposure: r.exposureSeconds != null ? `${r.exposureSeconds} s` : dash,
    match: statusLabel(r),
  }));

  const footer = (
    <>
      <Btn size="sm" onClick={close}>
        {phase === 'done'
          ? m.calibration_import_close()
          : m.calibration_import_cancel()}
      </Btn>
      {phase !== 'done' && (
        <>
          <Btn
            size="sm"
            onClick={() => void pickFiles()}
            disabled={phase === 'previewing' || phase === 'confirming'}
          >
            {rows.length > 0
              ? m.calibration_import_pick_other()
              : m.calibration_import_pick()}
          </Btn>
          <Btn
            size="sm"
            variant="primary"
            onClick={() => void confirm()}
            disabled={
              phase !== 'preview' ||
              selected.length === 0 ||
              needsCamera ||
              locationId === ''
            }
            data-testid="import-masters-confirm"
          >
            {m.calibration_import_confirm({ count: selected.length })}
          </Btn>
        </>
      )}
    </>
  );

  return (
    <Modal
      open={open}
      onClose={close}
      title={m.calibration_import_open()}
      size="xl"
      footer={footer}
      data-testid="import-masters-dialog"
    >
      {error && <Banner variant="danger">{error}</Banner>}
      {phase === 'idle' && <p>{m.calibration_import_intro()}</p>}
      {phase === 'previewing' && <p>{m.calibration_import_previewing()}</p>}
      {(phase === 'preview' || phase === 'confirming') && (
        <>
          <Table columns={columns} rows={tableRows} />
          {calibrationLocations.length === 0 ? (
            <Banner variant="warn">{m.calibration_import_no_location()}</Banner>
          ) : (
            <label>
              {m.calibration_import_location()}{' '}
              <select
                className={selectBase}
                value={locationId}
                onChange={(e) => setLocationId(e.target.value)}
              >
                {calibrationLocations.map((l) => (
                  <option key={l.location.id} value={l.location.id}>
                    {l.location.name}
                  </option>
                ))}
              </select>
            </label>
          )}
          {needsCamera && <p>{m.calibration_import_camera_needed()}</p>}
        </>
      )}
      {phase === 'done' && (
        <ul data-testid="import-masters-results">
          {results.map((r, i) => (
            <li key={i}>
              {r.path.display}: {outcomeLabel(r.outcome, masterLabel)}
            </li>
          ))}
        </ul>
      )}
    </Modal>
  );
}

function notMasterReason(
  reason: 'not_an_image' | 'not_calibration' | 'raw_frame',
) {
  switch (reason) {
    case 'not_an_image':
      return m.calibration_import_reason_not_an_image();
    case 'not_calibration':
      return m.calibration_import_reason_not_calibration();
    case 'raw_frame':
      return m.calibration_import_reason_raw_frame();
  }
}

function outcomeLabel(
  o: MasterImportOutcome,
  masterLabel: (id: string) => string,
): string {
  switch (o.outcome) {
    case 'imported':
      return m.calibration_import_outcome_imported();
    case 'imported_version':
      return m.calibration_import_outcome_imported_version({
        master: masterLabel(o.of),
      });
    case 'skipped_duplicate':
      return m.calibration_import_outcome_skipped_duplicate();
    case 'camera_needed':
      return m.calibration_import_outcome_camera_needed();
    case 'not_imported':
      return m.calibration_import_outcome_not_imported();
    case 'failed':
      return m.calibration_import_outcome_failed({ message: o.message });
    case 'own_copy':
      return m.calibration_import_outcome_own_copy();
  }
}
