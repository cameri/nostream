import { z } from 'zod'

export const validateSchema = <T extends z.ZodTypeAny>(schema: T) => (input: unknown) => {
  const result = schema.safeParse(input)
  if (!result.success) {
    return { value: undefined, error: result.error }
  }
  return { value: result.data, error: undefined }
}

export const attemptValidation = <T extends z.ZodTypeAny>(schema: T) => (input: unknown): z.infer<T> =>
  schema.parse(input)
