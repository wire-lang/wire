// UartRx::<8>  (src/root.wire)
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
    wire valid_t0 = valid & dst_ready ? 1'b0 : valid;
    wire state_t0 = timer != 19'd0;
    wire [1:0] state_tag = state[4:3];
    wire state_t1 = ~line;
    wire [18:0] timer_t0 = {prescale, 3'd0};
    wire [4:0] state_t2 = {RxState_Idle, 3'd0};
    wire [18:0] timer_t1 = timer_t0 - 19'd1;
    wire [2:0] state_t3 = state[2:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] shift_t0 = {line, shift};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [4:0] state_t4 = state_t3 == 3'd7 ? {RxState_Stop, 3'd0} : {RxState_Data, state_t3 + 3'd1};
    reg overrun_t0;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: overrun_t0 = 1'b0;
            default: overrun_t0 = line ? valid : 1'b0;
        endcase
    end
    reg framing_t0;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: framing_t0 = 1'b0;
            default: framing_t0 = line ? 1'b0 : 1'b1;
        endcase
    end
    reg valid_t1;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: valid_t1 = valid_t0;
            default: valid_t1 = line ? 1'b1 : valid_t0;
        endcase
    end
    reg [18:0] timer_t2;
    always @* begin
        case (state_tag)
            RxState_Idle: timer_t2 = state_t1 ? (timer_t0 >> 1) - 19'd2 : timer;
            RxState_Start: timer_t2 = line ? timer : timer_t1;
            RxState_Data: timer_t2 = timer_t1;
            default: timer_t2 = timer;
        endcase
    end
    wire receiving_t0 = state_tag == RxState_Idle ? (state_t1 ? 1'b1 : 1'b0) : receiving;
    reg [7:0] shift_t1;
    always @* begin
        case (state_tag)
            RxState_Idle: shift_t1 = state_t1 ? 8'd0 : shift;
            RxState_Data: shift_t1 = shift_t0[8:1];
            default: shift_t1 = shift;
        endcase
    end
    reg [4:0] state_t5;
    always @* begin
        case (state_tag)
            RxState_Idle: state_t5 = state_t1 ? {RxState_Start, 3'd0} : state;
            RxState_Start: state_t5 = line ? state_t2 : {RxState_Data, 3'd0};
            RxState_Data: state_t5 = state_t4;
            default: state_t5 = state_t2;
        endcase
    end
    reg [7:0] word_t0;
    always @* begin
        case (state_tag)
            RxState_Idle, RxState_Start, RxState_Data: word_t0 = word;
            default: word_t0 = line ? shift : word;
        endcase
    end
    wire receiving_t1 = state_t0 ? receiving : receiving_t0;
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
            state <= state_t0 ? state : state_t5;
            timer <= state_t0 ? timer - 19'd1 : timer_t2;
            line <= rxd;
            receiving <= receiving_t1;
            word <= state_t0 ? word : word_t0;
            valid <= state_t0 ? valid_t0 : valid_t1;
            overrun <= state_t0 ? 1'b0 : overrun_t0;
            framing <= state_t0 ? 1'b0 : framing_t0;
        end
    end
    always @(posedge clk) begin
        shift <= state_t0 ? shift : shift_t1;
    end
    assign dst_valid = valid;
    assign dst_data = word;
    assign busy = receiving;
    assign overrun_error = overrun;
    assign frame_error = framing;
endmodule
