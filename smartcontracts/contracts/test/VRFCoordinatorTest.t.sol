// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "forge-std/Test.sol";
import {VRFCoordinator} from "../src/VRFCoordinator.sol";
import {DiceGame} from "../src/DiceGame.sol";

/**
 * @title VRFCoordinatorTest
 * @dev Tests for VRFCoordinator contract with proof verification
 */
contract VRFCoordinatorTest is Test {
    VRFCoordinator coordinator;
    DiceGame diceGame;
    
    // Test accounts
    address backend = address(1);
    uint256 backendPrivateKey = 0xA11CE; // Private key for backend
    bytes32 backendPubKeyHash;
    
    function setUp() public {
        // Calculate the public key hash for the backend address
        address signer = vm.addr(backendPrivateKey);
        backendPubKeyHash = keccak256(abi.encodePacked(signer));
        
        // Deploy contracts
        coordinator = new VRFCoordinator(backend, backendPubKeyHash);
        diceGame = new DiceGame(address(coordinator));
    }
    
    function testRequestRandomNumber() public {
        // Request random numbers as the dice game
        vm.prank(address(diceGame));
        uint32 numNumbers = 1;
        uint256 clientSeed = 42;
        
        uint256 requestId = coordinator.requestRandomNumbers(numNumbers, clientSeed);
        
        // Verify client seed was stored correctly
        assertEq(coordinator.getClientSeed(requestId), clientSeed);
    }
    
    function testClientSeedStorage() public {
        // Request random numbers with different seeds as the dice game
        uint256 seed1 = 100;
        uint256 seed2 = 200;
        
        vm.prank(address(diceGame));
        uint256 requestId1 = coordinator.requestRandomNumbers(1, seed1);
        vm.prank(address(diceGame));
        uint256 requestId2 = coordinator.requestRandomNumbers(1, seed2);
        
        // Check seeds were stored correctly
        assertEq(coordinator.getClientSeed(requestId1), seed1);
        assertEq(coordinator.getClientSeed(requestId2), seed2);
    }
    
    function testFulfillRequestWithValidProof() public {
        // Request a random number using the DiceGame contract
        vm.prank(address(diceGame));
        uint256 requestId = diceGame.rollDice();
        
        // Create random numbers to fulfill the request
        uint256[] memory randomNumbers = new uint256[](1);
        randomNumbers[0] = uint256(keccak256("test seed"));
        
        // Create a valid signature for the request
        bytes32 dataHash = keccak256(
            abi.encode(
                requestId, 
                coordinator.getClientSeed(requestId), 
                randomNumbers
            )
        );
        
        // Sign the data hash with the backend signer's private key
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(backendPrivateKey, dataHash);
        bytes memory validProof = abi.encodePacked(r, s, v);
        
        // Fulfill the request from the backend account
        vm.prank(backend);
        coordinator.fulfillRequest(requestId, randomNumbers, validProof);
        
        // Verify the request was marked as fulfilled
        assertTrue(coordinator.fulfilled(requestId), "Request should be fulfilled");
    }
    
    function testFulfillRequestWithInvalidProof() public {
        // Request a random number
        vm.prank(address(diceGame));
        uint256 requestId = diceGame.rollDice();
        
        // Create random numbers to fulfill the request
        uint256[] memory randomNumbers = new uint256[](1);
        randomNumbers[0] = uint256(keccak256("test seed"));
        
        // Create a valid signature for a DIFFERENT hash (wrong numbers)
        uint256[] memory wrongNumbers = new uint256[](1);
        wrongNumbers[0] = uint256(keccak256("wrong seed"));
        
        bytes32 wrongDataHash = keccak256(
            abi.encode(
                requestId, 
                coordinator.getClientSeed(requestId), 
                wrongNumbers
            )
        );
        
        // Sign the wrong data hash
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(backendPrivateKey, wrongDataHash);
        bytes memory invalidProof = abi.encodePacked(r, s, v);
        
        // Try to fulfill with the wrong proof
        vm.expectRevert("invalid proof");
        vm.prank(backend);
        coordinator.fulfillRequest(requestId, randomNumbers, invalidProof);
        
        // Verify the request is still not fulfilled
        assertFalse(coordinator.fulfilled(requestId), "Request should not be fulfilled");
    }
    
    function testUnauthorizedFulfillment() public {
        // Request a random number
        vm.prank(address(diceGame));
        uint256 requestId = diceGame.rollDice();
        
        // Create random numbers
        uint256[] memory randomNumbers = new uint256[](1);
        randomNumbers[0] = uint256(keccak256("test seed"));
        
        // Create a valid signature
        bytes32 dataHash = keccak256(
            abi.encode(
                requestId, 
                coordinator.getClientSeed(requestId), 
                randomNumbers
            )
        );
        
        // Sign the data hash
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(backendPrivateKey, dataHash);
        bytes memory validProof = abi.encodePacked(r, s, v);
        
        // Try to fulfill from a non-backend account
        vm.prank(address(2)); // Use a random address that's not the backend
        vm.expectRevert("unauthorized");
        coordinator.fulfillRequest(requestId, randomNumbers, validProof);
        
        // Verify the request is still not fulfilled
        assertFalse(coordinator.fulfilled(requestId), "Request should not be fulfilled");
    }
    
    function testUpdateBackend() public {
        // Create a new backend address and key
        address newBackend = address(2);
        uint256 newPrivateKey = 0xB0B;
        address newSigner = vm.addr(newPrivateKey);
        bytes32 newPubKeyHash = keccak256(abi.encodePacked(newSigner));
        
        // Update the backend from the current backend account
        vm.prank(backend);
        coordinator.updateBackend(newBackend, newPubKeyHash);
        
        // Verify the backend was updated
        assertEq(coordinator.backend(), newBackend);
        assertEq(coordinator.backendPubKeyHash(), newPubKeyHash);
        
        // Verify that the old backend can no longer update
        vm.expectRevert("only current backend");
        vm.prank(backend);
        coordinator.updateBackend(address(1), bytes32(uint256(1)));
    }

    /**
     * @notice Test fulfilling a request with multiple random numbers
     */
    function testFulfillRequestWithMultipleRandomNumbers() public {
        // Request random numbers through the DiceGame contract
        // This ensures proper registration of the consumer
        vm.startPrank(address(0x888)); // Random user address
        uint32 numWords = 5; // Request 5 random numbers
        
        // Modify DiceGame to request multiple random numbers
        // First, we need to deploy a custom consumer for multiple numbers
        MockVRFConsumer mockConsumer = new MockVRFConsumer(address(coordinator));
        
        // Request with multiple words
        uint256 clientSeed = 123;
        uint256 requestId = mockConsumer.requestRandomNumbers(numWords, clientSeed);
        vm.stopPrank();
        
        // Prepare multiple random numbers
        uint256[] memory randomNumbers = new uint256[](numWords);
        for (uint256 i = 0; i < numWords; i++) {
            randomNumbers[i] = i + 1000; // 1000, 1001, 1002, 1003, 1004
        }

        // Create proof
        bytes32 dataHash = keccak256(
            abi.encode(
                requestId, 
                clientSeed, 
                randomNumbers
            )
        );
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(backendPrivateKey, dataHash);
        bytes memory proof = abi.encodePacked(r, s, v);

        // Fulfill should work with multiple random numbers
        vm.prank(backend);
        coordinator.fulfillRequest(requestId, randomNumbers, proof);

        // Check that the request is now fulfilled
        assertTrue(coordinator.fulfilled(requestId), "Request should be fulfilled");
        
        // Verify the consumer received all numbers
        for (uint256 i = 0; i < numWords; i++) {
            assertEq(mockConsumer.randomNumbers(i), randomNumbers[i], "Random number not correctly passed");
        }
    }

    /**
     * @notice Test rejecting when the backend submits modified random numbers
     */
    function testRejectModifiedRandomNumbers() public {
        // Request random numbers as the dice game
        vm.prank(address(diceGame));
        uint32 numWords = 3;
        uint256 clientSeed = 456;
        uint256 requestId = coordinator.requestRandomNumbers(
            numWords,
            clientSeed
        );

        // Original set of random numbers
        uint256[] memory correctRandomNumbers = new uint256[](numWords);
        for (uint256 i = 0; i < numWords; i++) {
            correctRandomNumbers[i] = i + 2000;
        }

        // Create valid proof for the correct numbers
        bytes32 correctDataHash = keccak256(
            abi.encode(
                requestId, 
                clientSeed, 
                correctRandomNumbers
            )
        );
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(backendPrivateKey, correctDataHash);
        bytes memory validProof = abi.encodePacked(r, s, v);

        // Create a modified set of random numbers (add 1 to each number)
        uint256[] memory modifiedRandomNumbers = new uint256[](numWords);
        for (uint256 i = 0; i < numWords; i++) {
            modifiedRandomNumbers[i] = correctRandomNumbers[i] + 1; // Modify each number
        }

        // Try to fulfill with valid proof but modified numbers
        vm.expectRevert("invalid proof");
        vm.prank(backend);
        coordinator.fulfillRequest(requestId, modifiedRandomNumbers, validProof);

        // The request should remain unfulfilled
        assertFalse(coordinator.fulfilled(requestId), "Request should remain unfulfilled");
    }

    /**
     * @notice Test protection against replay attacks 
     * (using a valid proof from one request for another)
     */
    function testProtectionAgainstReplayAttacks() public {
        // Create a mock consumer that we can easily use to make requests
        MockVRFConsumer mockConsumer = new MockVRFConsumer(address(coordinator));
        
        vm.startPrank(address(0x999)); // Random user address
        // Create first request
        uint256 clientSeed1 = 789;
        uint256 requestId1 = mockConsumer.requestRandomNumbers(1, clientSeed1);

        // Create second request
        uint256 clientSeed2 = 987;
        uint256 requestId2 = mockConsumer.requestRandomNumbers(1, clientSeed2);
        vm.stopPrank();

        // Prepare random numbers for first request
        uint256[] memory randomNumbers = new uint256[](1);
        randomNumbers[0] = 3000;

        // Create proof for the first request
        bytes32 dataHash = keccak256(
            abi.encode(
                requestId1, 
                clientSeed1, 
                randomNumbers
            )
        );
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(backendPrivateKey, dataHash);
        bytes memory proof = abi.encodePacked(r, s, v);

        // Fulfill the first request
        vm.prank(backend);
        coordinator.fulfillRequest(requestId1, randomNumbers, proof);

        // Verify first request is fulfilled
        assertTrue(coordinator.fulfilled(requestId1), "First request should be fulfilled");

        // Try to use the same proof for the second request
        vm.expectRevert("invalid proof");
        vm.prank(backend);
        coordinator.fulfillRequest(requestId2, randomNumbers, proof);

        // The second request should remain unfulfilled
        assertFalse(coordinator.fulfilled(requestId2), "Second request should remain unfulfilled");
    }
}

/**
 * @title MockVRFConsumer 
 * @dev Mock VRF consumer for testing multiple random numbers and replay attacks
 */
contract MockVRFConsumer {
    VRFCoordinator private coordinator;
    mapping(uint256 => bool) public fulfilled;
    uint256[] public randomNumbers;
    
    constructor(address _coordinator) {
        coordinator = VRFCoordinator(_coordinator);
    }
    
    function requestRandomNumbers(uint32 numWords, uint256 seed) external returns (uint256) {
        return coordinator.requestRandomNumbers(numWords, seed);
    }
    
    function rawFulfillRandomNumbers(uint256 requestId, uint256[] calldata _randomNumbers) external {
        require(msg.sender == address(coordinator), "Only coordinator");
        
        // Store the random numbers
        delete randomNumbers;
        for (uint256 i = 0; i < _randomNumbers.length; i++) {
            randomNumbers.push(_randomNumbers[i]);
        }
        
        fulfilled[requestId] = true;
    }
}
