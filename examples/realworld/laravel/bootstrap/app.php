<?php

declare(strict_types=1);

use App\Core\Exceptions\ForbiddenException;
use App\Core\Exceptions\NotFoundException;
use App\Core\Exceptions\Resources\ExceptionResource;
use Illuminate\Auth\Access\AuthorizationException;
use Illuminate\Auth\AuthenticationException;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Foundation\Application;
use Illuminate\Foundation\Configuration\Exceptions;
use Illuminate\Foundation\Configuration\Middleware;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\AccessDeniedHttpException;
use Symfony\Component\HttpKernel\Exception\NotFoundHttpException;

return Application::configure(basePath: dirname(__DIR__))
    ->withRouting(
        web: __DIR__.'/../routes/web.php',
        api: __DIR__.'/../routes/api.php',
        commands: __DIR__.'/../routes/console.php',
        health: '/up',
    )
    ->withMiddleware(function (Middleware $middleware): void {
        // An API: a guest gets a 401, never a redirect to a login page.
        $middleware->redirectGuestsTo(fn () => null);
    })
    ->withExceptions(function (Exceptions $exceptions): void {
        // RealWorld's error shape: {"errors": {"<field>": ["<message>"]}}.
        $errors = fn (string $field, string $message, int $status) => response()->json(['errors' => [$field => [$message]]], $status);

        $exceptions->render(function (ModelNotFoundException $e) use ($errors) {
            $field = match (class_basename($e->getModel())) {
                'User' => 'profile',
                'Comment' => 'comment',
                default => 'article',
            };

            return $errors($field, 'not found', 404);
        });

        $exceptions->render(fn (NotFoundHttpException $e) => $e->getPrevious() instanceof ModelNotFoundException
            ? null
            : $errors('body', 'not found', 404));

        $exceptions->render(fn (AuthenticationException $e) => $errors('token', 'is missing', 401));

        $exceptions->render(fn (AuthorizationException|AccessDeniedHttpException $e, $request) => $errors($request->route('comment') ? 'comment' : 'article', 'forbidden', 403));

        // `user.email` is `email`; a value already taken is a 409.
        $exceptions->render(function (ValidationException $e) {
            $errors = [];
            foreach ($e->errors() as $key => $messages) {
                $errors[str($key)->afterLast('.')->toString()] = $messages;
            }
            $taken = collect($e->validator->failed())->flatten(1)->keys()->contains('Unique');

            return response()->json(['errors' => $errors], $taken ? 409 : 422);
        });
    })->create();
