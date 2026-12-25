<?php

declare(strict_types=1);

namespace App\Articles\Requests;

use Illuminate\Contracts\Validation\ValidationRule;
use Illuminate\Foundation\Http\FormRequest;

class UpdateArticleRequest extends FormRequest
{
    /**
     * Determine if the user is authorized to make this request.
     */
    public function authorize(): bool
    {
        return true;
    }

    public function prepareForValidation(): void
    {
        $this->merge($this->input('article', []));
    }

    /**
     * Get the validation rules that apply to the request.
     *
     * @return array<string, ValidationRule|array<mixed>|string>
     */
    public function rules(): array
    {
        return [
            'article.title' => ['sometimes', 'required', 'string', 'max:255'],
            'article.description' => ['sometimes', 'required', 'string', 'max:255'],
            'article.body' => ['sometimes', 'required', 'string'],
            'article.tagList' => ['sometimes', 'present', 'array'],
            'article.tagList.*' => ['string'],
        ];
    }
}
