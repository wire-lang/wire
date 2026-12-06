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
    reg [4:0] state;
    initial state = 5'd0;
    reg [18:0] timer;
    initial timer = 19'd0;
    reg line;
    initial line = 1'd1;
    reg receiving;
    initial receiving = 1'd0;
    reg [7:0] word;
    initial word = 8'd0;
    reg valid;
    initial valid = 1'd0;
    reg overrun;
    initial overrun = 1'd0;
    reg framing;
    initial framing = 1'd0;
    reg [7:0] shift;
    initial shift = 8'd0;
    wire _t3 = valid;
    wire [7:0] _t4 = word;
    wire _t5 = receiving;
    wire _t6 = overrun;
    wire _t7 = framing;
    wire _t20 = valid & dst_ready;
    wire _t22 = _t20 ? 1'd0 : valid;
    wire _t24 = timer != 19'd0;
    wire [18:0] _t26 = timer - 19'd1;
    wire [1:0] _t27 = state[4:3];
    wire _t29 = _t27 == 2'd0;
    wire _t31 = ~line;
    wire [18:0] _t35 = {prescale, 3'd0};
    wire [18:0] _t37 = _t35 >> 1'd1;
    wire [18:0] _t39 = _t37 - 19'd2;
    wire [4:0] _t42 = {2'd1, 3'd0};
    wire [18:0] _t43 = _t31 ? _t39 : timer;
    wire _t44 = _t31 ? 1'd1 : 1'd0;
    wire [7:0] _t45 = _t31 ? 8'd0 : shift;
    wire [4:0] _t46 = _t31 ? _t42 : state;
    wire [1:0] _t47 = state[4:3];
    wire _t49 = _t47 == 2'd1;
    wire [4:0] _t52 = {2'd0, 3'd0};
    wire [18:0] _t54 = {prescale, 3'd0};
    wire [18:0] _t56 = _t54 - 19'd1;
    wire [4:0] _t59 = {2'd2, 3'd0};
    wire [18:0] _t60 = line ? timer : _t56;
    wire [4:0] _t61 = line ? _t52 : _t59;
    wire [2:0] _t62 = state[2:0];
    wire [1:0] _t63 = state[4:3];
    wire _t65 = _t63 == 2'd2;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t66 = state[2:0];
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t67 = {line, shift};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t68 = _t67[8:1];
    wire [18:0] _t70 = {prescale, 3'd0};
    wire [18:0] _t72 = _t70 - 19'd1;
    wire _t74 = _t62 == 3'd7;
    wire [4:0] _t77 = {2'd3, 3'd0};
    wire [2:0] _t79 = _t62 + 3'd1;
    wire [4:0] _t81 = {2'd2, _t79};
    wire [4:0] _t82 = _t74 ? _t77 : _t81;
    wire [4:0] _t85 = {2'd0, 3'd0};
    wire _t88 = line ? valid : 1'd0;
    wire _t89 = line ? 1'd0 : 1'd1;
    wire _t90 = line ? 1'd1 : _t22;
    wire [7:0] _t91 = line ? shift : word;
    wire _t92 = _t65 ? 1'd0 : _t88;
    wire _t93 = _t65 ? 1'd0 : _t89;
    wire _t94 = _t65 ? _t22 : _t90;
    wire [18:0] _t95 = _t65 ? _t72 : timer;
    wire [7:0] _t96 = _t65 ? _t68 : shift;
    wire [4:0] _t97 = _t65 ? _t82 : _t85;
    wire [7:0] _t98 = _t65 ? word : _t91;
    wire _t99 = _t49 ? 1'd0 : _t92;
    wire _t100 = _t49 ? 1'd0 : _t93;
    wire _t101 = _t49 ? _t22 : _t94;
    wire [18:0] _t102 = _t49 ? _t60 : _t95;
    wire [7:0] _t103 = _t49 ? shift : _t96;
    wire [4:0] _t104 = _t49 ? _t61 : _t97;
    wire [7:0] _t105 = _t49 ? word : _t98;
    wire _t106 = _t29 ? 1'd0 : _t99;
    wire _t107 = _t29 ? 1'd0 : _t100;
    wire _t108 = _t29 ? _t22 : _t101;
    wire [18:0] _t109 = _t29 ? _t43 : _t102;
    wire _t110 = _t29 ? _t44 : receiving;
    wire [7:0] _t111 = _t29 ? _t45 : _t103;
    wire [4:0] _t112 = _t29 ? _t46 : _t104;
    wire [7:0] _t113 = _t29 ? word : _t105;
    wire _t114 = _t24 ? 1'd0 : _t106;
    wire _t115 = _t24 ? 1'd0 : _t107;
    wire _t116 = _t24 ? _t22 : _t108;
    wire [18:0] _t117 = _t24 ? _t26 : _t109;
    wire _t118 = _t24 ? receiving : _t110;
    wire [7:0] _t119 = _t24 ? shift : _t111;
    wire [4:0] _t120 = _t24 ? state : _t112;
    wire [7:0] _t121 = _t24 ? word : _t113;
    always @(posedge clk) begin
        if (rst) begin
            state <= 5'd0;
            timer <= 19'd0;
            line <= 1'd1;
            receiving <= 1'd0;
            word <= 8'd0;
            valid <= 1'd0;
            overrun <= 1'd0;
            framing <= 1'd0;
        end else begin
            state <= _t120;
            timer <= _t117;
            line <= rxd;
            receiving <= _t118;
            word <= _t121;
            valid <= _t116;
            overrun <= _t114;
            framing <= _t115;
        end
    end
    always @(posedge clk) begin
        shift <= _t119;
    end
    assign dst_valid = _t3;
    assign dst_data = _t4;
    assign busy = _t5;
    assign overrun_error = _t6;
    assign frame_error = _t7;
endmodule
