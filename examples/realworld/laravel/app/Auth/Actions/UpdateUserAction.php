<?php

declare(strict_types=1);

namespace App\Auth\Actions;

use App\Auth\Requests\UpdateUserRequest;
use App\Auth\Resources\UserResource;
use App\Core\Exceptions\NotFoundException;
use Illuminate\Support\Facades\Auth;

class UpdateUserAction
{
    /**
     * @throws NotFoundException
     */
    public function execute(UpdateUserRequest $request): UserResource
    {
        $user = Auth::user();

        throw_unless($user, NotFoundException::class);

        $data = $request->validated()['user'] ?? [];
        if (isset($data['password'])) {
            $data['password'] = \Illuminate\Support\Facades\Hash::make($data['password']);
        }
        $user->forceFill($data)->save();

        return new UserResource($user, str((string) $request->header('Authorization'))->after('Token ')->toString());
    }
}
