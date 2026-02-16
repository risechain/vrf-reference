// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {IVRFConsumer} from "./VRFCoordinatorV2.sol";

interface IVRFCoordinator {
    function requestRandomNumbers(uint32, uint256) external returns (uint256);
}

contract DiceGame is IVRFConsumer {
    IVRFCoordinator public immutable coordinator;
    mapping(uint256 => address) private requestOwner;
    
    // Events
    event DiceRollRequested(uint256 indexed requestId, address indexed player);
    event DiceRollCompleted(uint256 indexed requestId, address indexed player, uint256 outcome);

    constructor(address _coord) { 
        require(_coord != address(0), "Invalid coordinator address");
        coordinator = IVRFCoordinator(_coord); 
    }

    function rollDice() external returns (uint256 requestId) {
        requestId = coordinator.requestRandomNumbers(1, uint256(blockhash(block.number-1)));
        requestOwner[requestId] = msg.sender;
        emit DiceRollRequested(requestId, msg.sender);
    }

    function rawFulfillRandomNumbers(
        uint256 requestId,
        uint256[] calldata randomNumbers
    ) external override {
        require(msg.sender == address(coordinator), "not coord");
        require(randomNumbers.length > 0, "empty random numbers");
        
        address player = requestOwner[requestId];
        require(player != address(0), "unknown request");
        
        uint256 outcome = (randomNumbers[0] % 6) + 1;
        emit DiceRollCompleted(requestId, player, outcome);
        
        // Clean up
        delete requestOwner[requestId];
    }
}
