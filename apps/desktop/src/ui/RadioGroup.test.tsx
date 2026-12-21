// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * RadioGroup tests (#1464-followup): our wiring over @base-ui-components/react
 * radio-group (labelled group, checked state from `value`, onChange, options
 * shape). Roving tabindex and arrow-key behaviour belong to base-ui and are not
 * re-tested here.
 */

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, it, expect, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { useState } from 'react';
// Convention: use userEvent for user-driven interactions; fireEvent for synthetic/edge cases.
// See src/test/userEvent.ts for the project setup helper.
import { setupUser } from '../test/userEvent';
import { RadioGroup, type RadioOption } from './RadioGroup';

const settingsCss = readFileSync(
  resolve(process.cwd(), 'src/styles/components/settings.css'),
  'utf8',
);

const OPTIONS: RadioOption[] = [
  { value: 'archive', label: 'Archive' },
  { value: 'trash', label: 'Trash' },
  { value: 'delete', label: 'Delete' },
];

function Harness({ initial = 'archive' }: { initial?: string }) {
  const [value, setValue] = useState(initial);
  return (
    <RadioGroup
      options={OPTIONS}
      value={value}
      onChange={setValue}
      aria-label="Destination"
    />
  );
}

describe('RadioGroup a11y', () => {
  it('renders a labelled radiogroup with radio items', () => {
    render(<Harness />);
    const group = screen.getByRole('radiogroup', { name: 'Destination' });
    expect(group).toBeInTheDocument();
    expect(screen.getAllByRole('radio')).toHaveLength(3);
  });

  it('marks only the selected item as aria-checked=true', () => {
    render(<Harness initial="trash" />);
    expect(screen.getByRole('radio', { name: 'Archive' })).toHaveAttribute(
      'aria-checked',
      'false',
    );
    expect(screen.getByRole('radio', { name: 'Trash' })).toHaveAttribute(
      'aria-checked',
      'true',
    );
    expect(screen.getByRole('radio', { name: 'Delete' })).toHaveAttribute(
      'aria-checked',
      'false',
    );
  });

  it('calls onChange when a radio item is clicked', async () => {
    const user = setupUser();
    const onChange = vi.fn();
    render(
      <RadioGroup
        options={OPTIONS}
        value="archive"
        onChange={onChange}
        aria-label="Destination"
      />,
    );
    await user.click(screen.getByRole('radio', { name: 'Trash' }));
    expect(onChange).toHaveBeenCalledWith('trash');
  });

  it('renders the desc text for RadioOption objects', () => {
    render(
      <RadioGroup
        options={[{ value: 'x', label: 'X', desc: 'Hint text' }]}
        value="x"
        onChange={vi.fn()}
        aria-label="Test"
      />,
    );
    expect(screen.getByText('Hint text')).toBeInTheDocument();
  });

  it('passes testId to data-testid on the radio item', () => {
    render(
      <RadioGroup
        options={[{ value: 'x', label: 'X', testId: 'my-option' }]}
        value="x"
        onChange={vi.fn()}
        aria-label="Test"
      />,
    );
    expect(screen.getByTestId('my-option')).toBeInTheDocument();
  });

  it('accepts plain string options', () => {
    render(
      <RadioGroup
        options={['alpha', 'beta']}
        value="alpha"
        onChange={vi.fn()}
        aria-label="Test"
      />,
    );
    expect(screen.getByRole('radio', { name: 'alpha' })).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: 'beta' })).toBeInTheDocument();
  });

  it('declares a focus-visible ring on .pv-radio matching the shared token', () => {
    const focusRule = settingsCss.match(
      /\.pv-radio:focus-visible\s*\{([^}]*)\}/,
    )?.[1];
    expect(focusRule).toContain('box-shadow: var(--pv-focus-ring)');
    expect(focusRule).toContain('outline: 2px solid transparent');
  });
});
