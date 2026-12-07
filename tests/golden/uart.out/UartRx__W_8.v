`timescale 1ns / 1ns
module UartRx__W_8 (
    input wire clk,
    input wire rst,
    input wire rxd,
    input wire [15:0] prescale,
    input wire dst_ready,
    output wire dst_valid,
    output wire [7:0] dst_data,
    output wire busy,
    output wire overrun_error,
    output wire frame_error
);
    localparam [1:0] RxState_Idle = 2'd0;
    localparam [1:0] RxState_Start = 2'd1;
    localparam [1:0] RxState_Data = 2'd2;
    localparam [1:0] RxState_Stop = 2'd3;
    reg [4:0] state;
    initial state = 5'd0;
    reg [18:0] timer;
    initial timer = 19'd0;
    reg line;
    initial line = 1'b1;
    reg receiving;
    initial receiving = 1'b0;
    reg [7:0] word;
    initial word = 8'd0;
    reg valid;
    initial valid = 1'b0;
    reg overrun;
    initial overrun = 1'b0;
    reg framing;
    initial framing = 1'b0;
    reg [7:0] shift;
    initial shift = 8'd0;
    wire _t22 = valid & dst_ready ? 1'b0 : valid;
    wire _t24 = timer != 19'd0;
    wire [1:0] state_tag = state[4:3];
    wire state_is_Idle = state_tag == RxState_Idle;
    wire _t31 = ~line;
    wire [18:0] _t35 = {prescale, 3'd0};
    wire state_is_Start = state_tag == RxState_Start;
    wire [4:0] _t52 = {RxState_Idle, 3'd0};
    wire [18:0] _t56 = _t35 - 19'd1;
    wire [2:0] _t62 = state[2:0];
    wire state_is_Data = state_tag == RxState_Data;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t67 = {line, shift};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [4:0] _t82 = _t62 == 3'd7 ? {RxState_Stop, 3'd0} : {RxState_Data, _t62 + 3'd1};
    wire [4:0] _t97 = state_is_Data ? _t82 : _t52;
    wire _t99 = state_is_Start ? 1'b0 : state_is_Data ? 1'b0 : line ? valid : 1'b0;
    wire _t100 = state_is_Start ? 1'b0 : state_is_Data ? 1'b0 : line ? 1'b0 : 1'b1;
    wire _t101 = state_is_Start ? _t22 : state_is_Data ? _t22 : line ? 1'b1 : _t22;
    wire [18:0] _t102 = state_is_Start ? (line ? timer : _t56) : state_is_Data ? _t56 : timer;
    wire [7:0] _t103 = state_is_Start ? shift : state_is_Data ? _t67[8:1] : shift;
    wire [4:0] _t104 = state_is_Start ? (line ? _t52 : {RxState_Data, 3'd0}) : _t97;
    wire [7:0] _t105 = state_is_Start ? word : state_is_Data ? word : line ? shift : word;
    wire _t106 = state_is_Idle ? 1'b0 : _t99;
    wire _t107 = state_is_Idle ? 1'b0 : _t100;
    wire _t108 = state_is_Idle ? _t22 : _t101;
    wire [18:0] _t109 = state_is_Idle ? (_t31 ? (_t35 >> 1) - 19'd2 : timer) : _t102;
    wire [7:0] _t111 = state_is_Idle ? (_t31 ? 8'd0 : shift) : _t103;
    wire [4:0] _t112 = state_is_Idle ? (_t31 ? {RxState_Start, 3'd0} : state) : _t104;
    wire [7:0] _t113 = state_is_Idle ? word : _t105;
    wire _t114 = _t24 ? 1'b0 : _t106;
    wire _t115 = _t24 ? 1'b0 : _t107;
    wire _t116 = _t24 ? _t22 : _t108;
    wire [18:0] _t117 = _t24 ? timer - 19'd1 : _t109;
    wire [7:0] _t119 = _t24 ? shift : _t111;
    wire [4:0] _t120 = _t24 ? state : _t112;
    wire [7:0] _t121 = _t24 ? word : _t113;
    always @(posedge clk) begin
        if (rst) begin
            state <= 5'd0;
            timer <= 19'd0;
            line <= 1'b1;
            receiving <= 1'b0;
            word <= 8'd0;
            valid <= 1'b0;
            overrun <= 1'b0;
            framing <= 1'b0;
        end else begin
            state <= _t120;
            timer <= _t117;
            line <= rxd;
            receiving <= _t24 ? receiving : state_is_Idle ? (_t31 ? 1'b1 : 1'b0) : receiving;
            word <= _t121;
            valid <= _t116;
            overrun <= _t114;
            framing <= _t115;
        end
    end
    always @(posedge clk) begin
        shift <= _t119;
    end
    assign dst_valid = valid;
    assign dst_data = word;
    assign busy = receiving;
    assign overrun_error = overrun;
    assign frame_error = framing;
endmodule
