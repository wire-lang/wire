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
    /* verilator lint_off UNUSEDSIGNAL */
    wire _t17 = 1'd0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t18 = 1'd0;
    wire _t19 = 1'd0;
    wire _t20 = valid & dst_ready;
    wire _t21 = 1'd0;
    wire _t22 = _t20 ? _t21 : valid;
    wire [18:0] _t23 = 19'd0;
    wire _t24 = timer != _t23;
    wire [18:0] _t25 = 19'd1;
    wire [18:0] _t26 = timer - _t25;
    wire [1:0] _t27 = state[4:3];
    wire [1:0] _t28 = 2'd0;
    wire _t29 = _t27 == _t28;
    wire _t30 = 1'd0;
    wire _t31 = ~line;
    wire _t32 = 1'd1;
    wire [7:0] _t33 = 8'd0;
    wire [2:0] _t34 = 3'd0;
    wire [18:0] _t35 = {prescale, _t34};
    wire _t36 = 1'd1;
    wire [18:0] _t37 = _t35 >> _t36;
    wire [18:0] _t38 = 19'd2;
    wire [18:0] _t39 = _t37 - _t38;
    wire [1:0] _t40 = 2'd1;
    wire [2:0] _t41 = 3'd0;
    wire [4:0] _t42 = {_t40, _t41};
    wire [18:0] _t43 = _t31 ? _t39 : timer;
    wire _t44 = _t31 ? _t32 : _t30;
    wire [7:0] _t45 = _t31 ? _t33 : shift;
    wire [4:0] _t46 = _t31 ? _t42 : state;
    wire [1:0] _t47 = state[4:3];
    wire [1:0] _t48 = 2'd1;
    wire _t49 = _t47 == _t48;
    wire [1:0] _t50 = 2'd0;
    wire [2:0] _t51 = 3'd0;
    wire [4:0] _t52 = {_t50, _t51};
    wire [2:0] _t53 = 3'd0;
    wire [18:0] _t54 = {prescale, _t53};
    wire [18:0] _t55 = 19'd1;
    wire [18:0] _t56 = _t54 - _t55;
    wire [2:0] _t57 = 3'd0;
    wire [1:0] _t58 = 2'd2;
    wire [4:0] _t59 = {_t58, _t57};
    wire [18:0] _t60 = line ? timer : _t56;
    wire [4:0] _t61 = line ? _t52 : _t59;
    wire [2:0] _t62 = state[2:0];
    wire [1:0] _t63 = state[4:3];
    wire [1:0] _t64 = 2'd2;
    wire _t65 = _t63 == _t64;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t66 = state[2:0];
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t67 = {line, shift};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t68 = _t67[8:1];
    wire [2:0] _t69 = 3'd0;
    wire [18:0] _t70 = {prescale, _t69};
    wire [18:0] _t71 = 19'd1;
    wire [18:0] _t72 = _t70 - _t71;
    wire [2:0] _t73 = 3'd7;
    wire _t74 = _t62 == _t73;
    wire [1:0] _t75 = 2'd3;
    wire [2:0] _t76 = 3'd0;
    wire [4:0] _t77 = {_t75, _t76};
    wire [2:0] _t78 = 3'd1;
    wire [2:0] _t79 = _t62 + _t78;
    wire [1:0] _t80 = 2'd2;
    wire [4:0] _t81 = {_t80, _t79};
    wire [4:0] _t82 = _t74 ? _t77 : _t81;
    wire [1:0] _t83 = 2'd0;
    wire [2:0] _t84 = 3'd0;
    wire [4:0] _t85 = {_t83, _t84};
    wire _t86 = 1'd1;
    wire _t87 = 1'd1;
    wire _t88 = line ? valid : _t18;
    wire _t89 = line ? _t19 : _t87;
    wire _t90 = line ? _t86 : _t22;
    wire [7:0] _t91 = line ? shift : word;
    wire _t92 = _t65 ? _t18 : _t88;
    wire _t93 = _t65 ? _t19 : _t89;
    wire _t94 = _t65 ? _t22 : _t90;
    wire [18:0] _t95 = _t65 ? _t72 : timer;
    wire [7:0] _t96 = _t65 ? _t68 : shift;
    wire [4:0] _t97 = _t65 ? _t82 : _t85;
    wire [7:0] _t98 = _t65 ? word : _t91;
    wire _t99 = _t49 ? _t18 : _t92;
    wire _t100 = _t49 ? _t19 : _t93;
    wire _t101 = _t49 ? _t22 : _t94;
    wire [18:0] _t102 = _t49 ? _t60 : _t95;
    wire [7:0] _t103 = _t49 ? shift : _t96;
    wire [4:0] _t104 = _t49 ? _t61 : _t97;
    wire [7:0] _t105 = _t49 ? word : _t98;
    wire _t106 = _t29 ? _t18 : _t99;
    wire _t107 = _t29 ? _t19 : _t100;
    wire _t108 = _t29 ? _t22 : _t101;
    wire [18:0] _t109 = _t29 ? _t43 : _t102;
    wire _t110 = _t29 ? _t44 : receiving;
    wire [7:0] _t111 = _t29 ? _t45 : _t103;
    wire [4:0] _t112 = _t29 ? _t46 : _t104;
    wire [7:0] _t113 = _t29 ? word : _t105;
    wire _t114 = _t24 ? _t18 : _t106;
    wire _t115 = _t24 ? _t19 : _t107;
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
