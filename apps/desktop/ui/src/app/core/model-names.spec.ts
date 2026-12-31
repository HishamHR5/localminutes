import { modelTitle } from './model-names';

describe('modelTitle', () => {
  it('gives normal names to the models of the list', () => {
    expect(['qwen3:8b', 'llama3.2:3b', 'gemma4:e4b', 'nomic-embed-text'].map(modelTitle)).toEqual([
      'Qwen 3 8B',
      'Llama 3.2 3B',
      'Gemma 4 E4B',
      'Nomic Embed Text',
    ]);
  });

  it('shows a model file without its extension', () => {
    expect(modelTitle('Mistral-Nemo-Q4_K_M.gguf')).toBe('Mistral-Nemo-Q4_K_M');
  });

  it('keeps the technical name of all other models', () => {
    for (const name of ['mistral-nemo:12b', 'qwen3', 'qwen3:8b-q4_K_M', 'hf.co/x/Llama-3.2:Q4', '–', '']) {
      expect(modelTitle(name)).toBe(name);
    }
  });
});
