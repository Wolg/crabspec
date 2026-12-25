<?php

declare(strict_types=1);

namespace App\Auth\Requests;

use Illuminate\Validation\Rule;

use Illuminate\Contracts\Validation\ValidationRule;
use Illuminate\Foundation\Http\FormRequest;

class UpdateUserRequest extends FormRequest
{
    /**
     * Determine if the user is authorized to make this request.
     */
    public function authorize(): bool
    {
        return true;
    }

    /**
     * Get the validation rules that apply to the request.
     *
     * @return array<string, ValidationRule|array<mixed>|string>
     */
    public function rules(): array
    {
        return [
            'user.username' => ['sometimes', 'required', 'string', 'max:255', Rule::unique('users', 'username')->ignore(auth()->id())],
            'user.email' => ['sometimes', 'required', 'string', 'email', 'max:255', Rule::unique('users', 'email')->ignore(auth()->id())],
            'user.password' => ['sometimes', 'required', 'string', 'min:8'],
            'user.image' => ['sometimes', 'nullable', 'string'],
            'user.bio' => ['sometimes', 'nullable', 'string'],
        ];
    }
}
