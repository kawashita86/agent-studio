import { describe, it, expect } from 'vitest'
import { mermaidThemeFor } from './MermaidDiagram'

describe('mermaidThemeFor', () => {
  it('uses the light mermaid theme only for the light app theme', () => {
    expect(mermaidThemeFor('light')).toBe('default')
    expect(mermaidThemeFor('dark')).toBe('dark')
    expect(mermaidThemeFor('midnight')).toBe('dark')
    expect(mermaidThemeFor('modern-workspace-soft')).toBe('dark')
  })
})
