// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { toLogEntry } from './logSubscription';

describe('toLogEntry', () => {
  it('maps null optionals to undefined', () => {
    const out = toLogEntry({
      id: 'aud:1',
      contractVersion: '2.0.0',
      time: 't',
      level: 'info',
      source: 'audit',
      message: 'm',
      requestId: null,
      entityType: 'plan',
    });
    expect(out.requestId).toBeUndefined();
    expect(out.entityType).toBe('plan');
    expect(out.id).toBe('aud:1');
  });
});
